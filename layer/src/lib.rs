//! VICE250 Vulkan implicit layer payload.
//!
//! Loaded by the Vulkan loader as an implicit layer.  It composites the VICE250
//! mod menu into the swapchain image just before the application presents it.
//!
//! The menu renderer (src/render.rs) produces a fully OPAQUE rectangular panel,
//! so the default presentation path is a single GPU copy of that panel over the
//! swapchain image: no read-back, no CPU blending.  The older alpha path is
//! still available (KYTY_VICE250_ALPHA=1, or automatically if a future renderer
//! ever leaves non-opaque pixels in the panel rect).
//!
//! The software UI render runs on a detached worker thread and is never done on
//! the present thread; the present path only uploads a finished frame into the
//! ring staging buffer with a memcpy when its generation is stale.
//!
//! Robustness rules:
//!   * every entry point forwards to the next layer / ICD on the chain,
//!   * all overlay work is wrapped in catch_unwind,
//!   * any Vulkan failure permanently disables the overlay for that VkDevice,
//!   * KYTY_VICE250_OFF=1 / VICE250_PAYLOAD=0 disable the payload entirely,
//!   * KYTY_VICE250_DEBUG=1 (alias VICE250_PAYLOAD_DEBUG=1) logs to
//!     /tmp/vice250-layer.log.

#![allow(
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    dead_code,
    unused_variables,
    unused_mut,
    unused_unsafe,
    clippy::all
)]

mod input;
mod render;

use ash::vk;
use ash::vk::Handle;
use std::collections::HashMap;
use std::ffi::CStr;
use std::io::Write as _;
use std::os::raw::{c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

// ---------------------------------------------------------------- constants

const VK_SUCCESS: i32 = 0;
const VK_ERROR_INITIALIZATION_FAILED: i32 = -9;

// Loader-only structure types from vk_layer.h (not part of the core headers).
const LOADER_INSTANCE_CREATE_INFO_STYPE: i32 = 47;
const LOADER_DEVICE_CREATE_INFO_STYPE: i32 = 48;
const LAYER_FUNCTION_LINK_INFO: i32 = 0;

const MAX_PNEXT_WALK: usize = 64;

// Opaque menu panel: mirrors src/render.rs (900x620 design, centred, scaled
// down only when the frame is smaller than the design, never upscaled).
const MENU_DESIGN_W: f32 = 900.0;
const MENU_DESIGN_H: f32 = 620.0;

/// Rect of the opaque menu panel inside a frame of the given size, as
/// (x, y, width, height).  This is exactly the rectangle src/render.rs fills
/// with alpha = 255 for the same frame size.
fn panel_rect(extent_w: u32, extent_h: u32) -> (u32, u32, u32, u32) {
    if extent_w == 0 || extent_h == 0 {
        return (0, 0, 0, 0);
    }
    let wf = extent_w as f32;
    let hf = extent_h as f32;
    let scale = (wf / MENU_DESIGN_W).min(hf / MENU_DESIGN_H).min(1.0);
    if !(scale > 0.0) || !scale.is_finite() {
        return (0, 0, extent_w, extent_h);
    }
    let pw = ((MENU_DESIGN_W * scale).floor() as i64)
        .max(1)
        .min(extent_w as i64) as u32;
    let ph = ((MENU_DESIGN_H * scale).floor() as i64)
        .max(1)
        .min(extent_h as i64) as u32;
    ((extent_w - pw) / 2, (extent_h - ph) / 2, pw, ph)
}

// ---------------------------------------------------------------- loader ABI

type VkVoidFn = Option<unsafe extern "system" fn()>;
type PfnGetInstanceProcAddr = unsafe extern "system" fn(vk::Instance, *const c_char) -> VkVoidFn;
type PfnGetDeviceProcAddr = unsafe extern "system" fn(vk::Device, *const c_char) -> VkVoidFn;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkNegotiateLayerInterface {
    s_type: i32,
    p_next: *mut c_void,
    loader_layer_interface_version: u32,
    pfn_get_instance_proc_addr: PfnGetInstanceProcAddr,
    pfn_get_device_proc_addr: PfnGetDeviceProcAddr,
    pfn_get_physical_device_proc_addr: VkVoidFn,
}

// Loader-internal structures (vk_layer.h).  These are passed to us through the
// pNext chains of vkCreateInstance / vkCreateDevice.
#[repr(C)]
#[derive(Clone, Copy)]
struct VkLayerInstanceLink {
    p_next: *const VkLayerInstanceLink,
    pfn_next_get_instance_proc_addr: PfnGetInstanceProcAddr,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkLayerDeviceLink {
    p_next: *const VkLayerDeviceLink,
    pfn_next_get_instance_proc_addr: PfnGetInstanceProcAddr,
    pfn_next_get_device_proc_addr: PfnGetDeviceProcAddr,
}

#[repr(C)]
#[derive(Clone, Copy)]
union LoaderLinkUnion {
    p_layer_info: *const c_void,
    pfn_next_get_instance_proc_addr: PfnGetInstanceProcAddr,
    pfn_next_get_device_proc_addr: PfnGetDeviceProcAddr,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct LoaderChainInfo {
    s_type: i32,
    p_next: *const c_void,
    function: i32,
    u: LoaderLinkUnion,
}

// ------------------------------------------------ next-layer function types
//
// NOTE: struct pointers are declared as *const c_void on purpose: this keeps the
// ABI identical to the real PFN types while avoiding generic-lifetime noise.

type FnCreateInstance = unsafe extern "system" fn(*const c_void, *const c_void, *mut vk::Instance) -> i32;
type FnCreateDevice =
    unsafe extern "system" fn(vk::PhysicalDevice, *const c_void, *const c_void, *mut vk::Device) -> i32;
type FnCreateSwapchain =
    unsafe extern "system" fn(vk::Device, *const c_void, *const c_void, *mut vk::SwapchainKHR) -> i32;
type FnQueuePresent = unsafe extern "system" fn(vk::Queue, *const c_void) -> i32;
type FnGetSwapchainImages =
    unsafe extern "system" fn(vk::Device, vk::SwapchainKHR, *mut u32, *mut vk::Image) -> i32;
type FnCreateCommandPool =
    unsafe extern "system" fn(vk::Device, *const c_void, *const c_void, *mut vk::CommandPool) -> i32;
type FnDestroyCommandPool = unsafe extern "system" fn(vk::Device, vk::CommandPool, *const c_void);
type FnAllocateCommandBuffers =
    unsafe extern "system" fn(vk::Device, *const c_void, *mut vk::CommandBuffer) -> i32;
type FnResetCommandPool =
    unsafe extern "system" fn(vk::Device, vk::CommandPool, vk::CommandPoolResetFlags) -> i32;
type FnBeginCommandBuffer = unsafe extern "system" fn(vk::CommandBuffer, *const c_void) -> i32;
type FnEndCommandBuffer = unsafe extern "system" fn(vk::CommandBuffer) -> i32;
type FnCmdPipelineBarrier = unsafe extern "system" fn(
    vk::CommandBuffer,
    vk::PipelineStageFlags,
    vk::PipelineStageFlags,
    vk::DependencyFlags,
    u32,
    *const c_void,
    u32,
    *const c_void,
    u32,
    *const c_void,
);
type FnCmdCopyBufferToImage =
    unsafe extern "system" fn(vk::CommandBuffer, vk::Buffer, vk::Image, vk::ImageLayout, u32, *const c_void);
type FnCmdCopyImageToBuffer =
    unsafe extern "system" fn(vk::CommandBuffer, vk::Image, vk::ImageLayout, vk::Buffer, u32, *const c_void);
type FnQueueSubmit = unsafe extern "system" fn(vk::Queue, u32, *const c_void, vk::Fence) -> i32;
type FnQueueWaitIdle = unsafe extern "system" fn(vk::Queue) -> i32;
type FnCreateFence =
    unsafe extern "system" fn(vk::Device, *const c_void, *const c_void, *mut vk::Fence) -> i32;
type FnDestroyFence = unsafe extern "system" fn(vk::Device, vk::Fence, *const c_void);
type FnWaitForFences = unsafe extern "system" fn(vk::Device, u32, *const vk::Fence, u32, u64) -> i32;
type FnResetFences = unsafe extern "system" fn(vk::Device, u32, *const vk::Fence) -> i32;
type FnResetCommandBuffer =
    unsafe extern "system" fn(vk::CommandBuffer, vk::CommandBufferResetFlags) -> i32;
type FnCreateBuffer =
    unsafe extern "system" fn(vk::Device, *const c_void, *const c_void, *mut vk::Buffer) -> i32;
type FnGetBufferMemoryRequirements = unsafe extern "system" fn(vk::Device, vk::Buffer, *mut c_void);
type FnAllocateMemory =
    unsafe extern "system" fn(vk::Device, *const c_void, *const c_void, *mut vk::DeviceMemory) -> i32;
type FnBindBufferMemory = unsafe extern "system" fn(vk::Device, vk::Buffer, vk::DeviceMemory, u64) -> i32;
type FnMapMemory =
    unsafe extern "system" fn(vk::Device, vk::DeviceMemory, u64, u64, vk::MemoryMapFlags, *mut *mut c_void) -> i32;
type FnUnmapMemory = unsafe extern "system" fn(vk::Device, vk::DeviceMemory);
type FnDestroyBuffer = unsafe extern "system" fn(vk::Device, vk::Buffer, *const c_void);
type FnFreeMemory = unsafe extern "system" fn(vk::Device, vk::DeviceMemory, *const c_void);
type FnGetDeviceQueue = unsafe extern "system" fn(vk::Device, u32, u32, *mut vk::Queue);
type FnGetPhysicalDeviceMemoryProperties = unsafe extern "system" fn(vk::PhysicalDevice, *mut c_void);
type FnGetPhysicalDeviceQueueFamilyProperties =
    unsafe extern "system" fn(vk::PhysicalDevice, *mut u32, *mut c_void);

// ---------------------------------------------------------------- settings/log

struct Settings {
    disabled: bool,
    debug: bool,
    /// Force the old read-back + CPU alpha blend path (default: opaque copy).
    alpha_mode: bool,
    /// Menu state file (override is for tests; the menu app writes the default).
    state_path: String,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// Truthy check that also works for digit-leading legacy variable names, which
/// a POSIX shell cannot export but which may still exist in the process env.
fn env_truthy(name: &str) -> bool {
    match std::env::var(name) {
        Ok(value) => {
            let value = value.trim().to_ascii_lowercase();
            !(value == "0" || value == "false" || value == "off" || value == "no" || value.is_empty())
        }
        Err(_) => false,
    }
}

fn env_text(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}

fn settings() -> &'static Settings {
    SETTINGS.get_or_init(|| {
        // KYTY_VICE250_OFF is the shell-safe primary; the old names keep working.
        let mut disabled = env_truthy("KYTY_VICE250_OFF");
        if let Ok(value) = std::env::var("VICE250_PAYLOAD") {
            let value = value.trim().to_ascii_lowercase();
            if value == "0" || value == "false" || value == "off" || value == "no" {
                disabled = true;
            }
        }
        if std::env::var_os("VICE250_PAYLOAD_DISABLE").is_some() {
            disabled = true;
        }
        let debug = env_truthy("KYTY_VICE250_DEBUG") || env_truthy("VICE250_PAYLOAD_DEBUG");
        let alpha_mode = env_truthy("KYTY_VICE250_ALPHA") || env_truthy("VICE250_PAYLOAD_ALPHA");
        let state_path = env_text("KYTY_VICE250_STATE")
            .or_else(|| env_text("VICE250_STATE"))
            .unwrap_or_else(|| "/dev/shm/vice250-state".to_string());
        Settings {
            disabled,
            debug,
            alpha_mode,
            state_path,
        }
    })
}

fn log(msg: &str) {
    if !settings().debug {
        return;
    }
    static LOG_FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    let file = LOG_FILE.get_or_init(|| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("/tmp/vice250-layer.log")
            .ok()
            .map(Mutex::new)
    });
    if let Some(m) = file {
        if let Ok(mut f) = m.lock() {
            let _ = f.write_all(format!("[vice250-layer pid={}] {}\n", std::process::id(), msg).as_bytes());
        }
    }
}

macro_rules! logf {
    ($($arg:tt)*) => {
        log(&format!($($arg)*))
    };
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

// ---------------------------------------------------------------- raw helpers

unsafe fn pnext_of(p_struct: *const c_void) -> *const c_void {
    if p_struct.is_null() {
        return std::ptr::null();
    }
    // VkBaseInStructure layout: { VkStructureType sType; const void* pNext; }
    let align = std::mem::align_of::<*const c_void>();
    let off = (std::mem::size_of::<i32>() + align - 1) & !(align - 1);
    *((p_struct as *const u8).add(off) as *const *const c_void)
}

unsafe fn find_loader_chain_info(p_next: *const c_void, stype: i32) -> *mut LoaderChainInfo {
    let mut cur = p_next;
    let mut guard = 0usize;
    while !cur.is_null() && guard < MAX_PNEXT_WALK {
        let s = *(cur as *const i32);
        if s == stype {
            let ci = cur as *mut LoaderChainInfo;
            if (*ci).function == LAYER_FUNCTION_LINK_INFO {
                return ci;
            }
        }
        cur = pnext_of(cur);
        guard += 1;
    }
    std::ptr::null_mut()
}

fn name_eq(a: &[u8], b: &[u8]) -> bool {
    a == b
}

unsafe fn hook_void_fn<T: Copy>(f: T) -> VkVoidFn {
    std::mem::transmute_copy::<T, VkVoidFn>(&f)
}

unsafe fn resolve_instance_fn<T: Copy>(
    gipa: PfnGetInstanceProcAddr,
    instance: vk::Instance,
    c_name: &[u8],
) -> Option<T> {
    let f = gipa(instance, c_name.as_ptr() as *const c_char)?;
    Some(std::mem::transmute_copy::<unsafe extern "system" fn(), T>(&f))
}

unsafe fn resolve_device_fn<T: Copy>(
    gdpa: PfnGetDeviceProcAddr,
    device: vk::Device,
    c_name: &[u8],
) -> Option<T> {
    let f = gdpa(device, c_name.as_ptr() as *const c_char)?;
    Some(std::mem::transmute_copy::<unsafe extern "system" fn(), T>(&f))
}

static INSTANCE_RAW: AtomicU64 = AtomicU64::new(0);

fn instance_handle() -> vk::Instance {
    vk::Instance::from_raw(INSTANCE_RAW.load(Ordering::Relaxed))
}

fn set_instance_handle(instance: vk::Instance) {
    INSTANCE_RAW.store(instance.as_raw(), Ordering::Relaxed);
}

// ---------------------------------------------------------------- global state

static NEXT_GIPA: Mutex<Option<PfnGetInstanceProcAddr>> = Mutex::new(None);

/// Fallback device-proc-addr of the most recently created device, used only if
/// the per-device registry lookup ever fails (keeps forwarding alive).
static LAST_CHAIN: Mutex<Option<(u64, PfnGetDeviceProcAddr)>> = Mutex::new(None);

static MEM_PROPS: Mutex<Option<vk::PhysicalDeviceMemoryProperties>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct DeviceFns {
    get_swapchain_images: FnGetSwapchainImages,
    create_command_pool: FnCreateCommandPool,
    destroy_command_pool: FnDestroyCommandPool,
    allocate_command_buffers: FnAllocateCommandBuffers,
    reset_command_pool: FnResetCommandPool,
    begin_command_buffer: FnBeginCommandBuffer,
    end_command_buffer: FnEndCommandBuffer,
    cmd_pipeline_barrier: FnCmdPipelineBarrier,
    cmd_copy_buffer_to_image: FnCmdCopyBufferToImage,
    cmd_copy_image_to_buffer: FnCmdCopyImageToBuffer,
    queue_submit: FnQueueSubmit,
    queue_wait_idle: FnQueueWaitIdle,
    create_fence: FnCreateFence,
    destroy_fence: FnDestroyFence,
    wait_for_fences: FnWaitForFences,
    reset_fences: FnResetFences,
    reset_command_buffer: FnResetCommandBuffer,
    create_buffer: FnCreateBuffer,
    get_buffer_memory_requirements: FnGetBufferMemoryRequirements,
    allocate_memory: FnAllocateMemory,
    bind_buffer_memory: FnBindBufferMemory,
    map_memory: FnMapMemory,
    unmap_memory: FnUnmapMemory,
    destroy_buffer: FnDestroyBuffer,
    free_memory: FnFreeMemory,
    get_device_queue: FnGetDeviceQueue,
}

struct StagingBuffer {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    mapped: usize, // host pointer stored as usize so DeviceState stays Send
    size: u64,     // requested capacity in bytes
}

struct SwapchainState {
    format: vk::Format,
    extent_w: u32,
    extent_h: u32,
    images: Vec<vk::Image>,
    images_queried: bool,
    enabled: bool,
}

struct DeviceState {
    device: vk::Device,
    physical_device: vk::PhysicalDevice,
    next_gipa: PfnGetInstanceProcAddr,
    next_gdpa: PfnGetDeviceProcAddr,
    queue: vk::Queue,
    queue_family: u32,
    fns: Option<DeviceFns>,
    fns_failed: bool,
    present_chain: Option<FnQueuePresent>,
    present_chain_failed: bool,
    swapchains: HashMap<u64, SwapchainState>,
    pipe: Option<PresentPipeline>,
    failed: bool,
    frames: u64,
    last_mode: u8,
}

static DEVICES: OnceLock<Mutex<HashMap<u64, DeviceState>>> = OnceLock::new();

fn devices() -> &'static Mutex<HashMap<u64, DeviceState>> {
    DEVICES.get_or_init(|| Mutex::new(HashMap::new()))
}

static QUEUES: OnceLock<Mutex<HashMap<u64, (u64, u32)>>> = OnceLock::new();

fn queues() -> &'static Mutex<HashMap<u64, (u64, u32)>> {
    QUEUES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Queue handle -> queue family index (for the family a present queue belongs to).
fn family_for_queue(queue: vk::Queue) -> Option<u32> {
    lock(queues()).get(&queue.as_raw()).map(|(_dev, family)| *family)
}

fn gdpa_for_device(device: vk::Device) -> Option<PfnGetDeviceProcAddr> {
    let raw = device.as_raw();
    {
        let g = lock(devices());
        if let Some(s) = g.get(&raw) {
            return Some(s.next_gdpa);
        }
    }
    let last = *lock(&LAST_CHAIN);
    last.map(|(_dev, f)| f)
}

fn device_for_swapchain(sc_raw: u64) -> Option<u64> {
    let g = lock(devices());
    for (dev, state) in g.iter() {
        if state.swapchains.contains_key(&sc_raw) {
            return Some(*dev);
        }
    }
    None
}

// ---------------------------------------------------------------- entry points

#[no_mangle]
pub unsafe extern "system" fn vkNegotiateLoaderLayerInterfaceVersion(
    p_version: *mut VkNegotiateLayerInterface,
) -> i32 {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if p_version.is_null() {
            return VK_ERROR_INITIALIZATION_FAILED;
        }
        let v = &mut *p_version;
        if v.loader_layer_interface_version < 2 {
            return VK_ERROR_INITIALIZATION_FAILED;
        }
        v.loader_layer_interface_version = 2;
        v.pfn_get_instance_proc_addr = vkGetInstanceProcAddr;
        v.pfn_get_device_proc_addr = vkGetDeviceProcAddr;
        v.pfn_get_physical_device_proc_addr = None;
        log("vkNegotiateLoaderLayerInterfaceVersion: negotiated interface v2");
        VK_SUCCESS
    }));
    match r {
        Ok(v) => v,
        Err(_) => VK_ERROR_INITIALIZATION_FAILED,
    }
}

#[no_mangle]
pub unsafe extern "system" fn vkGetInstanceProcAddr(instance: vk::Instance, p_name: *const c_char) -> VkVoidFn {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        instance_proc_addr_inner(instance, p_name)
    }));
    match r {
        Ok(v) => v,
        Err(_) => None,
    }
}

#[no_mangle]
pub unsafe extern "system" fn vkGetDeviceProcAddr(device: vk::Device, p_name: *const c_char) -> VkVoidFn {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        device_proc_addr_inner(device, p_name)
    }));
    match r {
        Ok(v) => v,
        Err(_) => None,
    }
}

#[no_mangle]
pub unsafe extern "system" fn vkCreateInstance(
    p_create_info: *const c_void,
    p_allocator: *const c_void,
    p_instance: *mut vk::Instance,
) -> i32 {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        create_instance_inner(p_create_info, p_allocator, p_instance)
    }));
    match r {
        Ok(v) => v,
        Err(_) => {
            log("vkCreateInstance: panic; returning VK_ERROR_INITIALIZATION_FAILED");
            VK_ERROR_INITIALIZATION_FAILED
        }
    }
}

#[no_mangle]
pub unsafe extern "system" fn vkCreateDevice(
    physical_device: vk::PhysicalDevice,
    p_create_info: *const c_void,
    p_allocator: *const c_void,
    p_device: *mut vk::Device,
) -> i32 {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        create_device_inner(physical_device, p_create_info, p_allocator, p_device)
    }));
    match r {
        Ok(v) => v,
        Err(_) => {
            log("vkCreateDevice: panic; returning VK_ERROR_INITIALIZATION_FAILED");
            VK_ERROR_INITIALIZATION_FAILED
        }
    }
}

#[no_mangle]
pub unsafe extern "system" fn vkCreateSwapchainKHR(
    device: vk::Device,
    p_create_info: *const c_void,
    p_allocator: *const c_void,
    p_swapchain: *mut vk::SwapchainKHR,
) -> i32 {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        create_swapchain_inner(device, p_create_info, p_allocator, p_swapchain)
    }));
    match r {
        Ok(v) => v,
        Err(_) => {
            log("vkCreateSwapchainKHR: panic; returning VK_ERROR_INITIALIZATION_FAILED");
            VK_ERROR_INITIALIZATION_FAILED
        }
    }
}

#[no_mangle]
pub unsafe extern "system" fn vkQueuePresentKHR(queue: vk::Queue, p_present_info: *const c_void) -> i32 {
    if !settings().disabled {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            try_overlay(queue, p_present_info);
        }));
        if r.is_err() {
            log("vkQueuePresentKHR: overlay panicked; continuing without overlay");
        }
    }
    match present_chain_for(queue, p_present_info) {
        Some(next) => next(queue, p_present_info),
        None => {
            log("vkQueuePresentKHR: no chained present function; dropping present");
            VK_SUCCESS
        }
    }
}

// --------------------------------------------------------------- proc address

unsafe fn instance_proc_addr_inner(instance: vk::Instance, p_name: *const c_char) -> VkVoidFn {
    if p_name.is_null() {
        return None;
    }
    let name = CStr::from_ptr(p_name).to_bytes();
    if name_eq(name, b"vkGetInstanceProcAddr") {
        return hook_void_fn::<PfnGetInstanceProcAddr>(vkGetInstanceProcAddr);
    }
    if name_eq(name, b"vkCreateInstance") {
        return hook_void_fn::<FnCreateInstance>(vkCreateInstance);
    }
    if name_eq(name, b"vkCreateDevice") {
        return hook_void_fn::<FnCreateDevice>(vkCreateDevice);
    }
    if name_eq(name, b"vkGetDeviceProcAddr") {
        return hook_void_fn::<PfnGetDeviceProcAddr>(vkGetDeviceProcAddr);
    }
    // Device-level entry points that we hook.  The loader normally asks for
    // these through vkGetDeviceProcAddr, but returning them here too covers
    // wrappers that resolve everything through the instance-level path.
    if name_eq(name, b"vkQueuePresentKHR") {
        return hook_void_fn::<FnQueuePresent>(vkQueuePresentKHR);
    }
    if name_eq(name, b"vkCreateSwapchainKHR") {
        return hook_void_fn::<FnCreateSwapchain>(vkCreateSwapchainKHR);
    }
    let gipa = *lock(&NEXT_GIPA);
    match gipa {
        Some(f) => f(instance, p_name),
        None => None,
    }
}

unsafe fn device_proc_addr_inner(device: vk::Device, p_name: *const c_char) -> VkVoidFn {
    if p_name.is_null() {
        return None;
    }
    let name = CStr::from_ptr(p_name).to_bytes();
    if name_eq(name, b"vkGetDeviceProcAddr") {
        return hook_void_fn::<PfnGetDeviceProcAddr>(vkGetDeviceProcAddr);
    }
    if name_eq(name, b"vkQueuePresentKHR") {
        return hook_void_fn::<FnQueuePresent>(vkQueuePresentKHR);
    }
    if name_eq(name, b"vkCreateSwapchainKHR") {
        return hook_void_fn::<FnCreateSwapchain>(vkCreateSwapchainKHR);
    }
    if device.is_null() {
        return None;
    }
    match gdpa_for_device(device) {
        Some(g) => g(device, p_name),
        None => None,
    }
}

// ------------------------------------------------------------- vkCreateInstance

unsafe fn create_instance_inner(
    p_create_info: *const c_void,
    p_allocator: *const c_void,
    p_instance: *mut vk::Instance,
) -> i32 {
    if p_create_info.is_null() || p_instance.is_null() {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let chain = find_loader_chain_info(pnext_of(p_create_info), LOADER_INSTANCE_CREATE_INFO_STYPE);
    if chain.is_null() {
        log("vkCreateInstance: no VkLayerInstanceCreateInfo on the pNext chain");
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let link = (*chain).u.p_layer_info as *const VkLayerInstanceLink;
    if link.is_null() {
        log("vkCreateInstance: null instance layer link");
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let next_gipa = (*link).pfn_next_get_instance_proc_addr;
    *lock(&NEXT_GIPA) = Some(next_gipa);

    // Advance the loader chain link for the layer below us.
    (*chain).u.p_layer_info = (*link).p_next as *const c_void;

    let next_create = match resolve_instance_fn::<FnCreateInstance>(
        next_gipa,
        vk::Instance::null(),
        b"vkCreateInstance\0",
    ) {
        Some(f) => f,
        None => {
            log("vkCreateInstance: next vkCreateInstance not found");
            return VK_ERROR_INITIALIZATION_FAILED;
        }
    };

    let res = next_create(p_create_info, p_allocator, p_instance);
    if res == VK_SUCCESS && !p_instance.is_null() {
        let inst = *p_instance;
        if !inst.is_null() {
            set_instance_handle(inst);
            log("vkCreateInstance: instance created");
        }
    }
    res
}

// --------------------------------------------------------------- vkCreateDevice

unsafe fn create_device_inner(
    physical_device: vk::PhysicalDevice,
    p_create_info: *const c_void,
    p_allocator: *const c_void,
    p_device: *mut vk::Device,
) -> i32 {
    if p_create_info.is_null() || p_device.is_null() {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let chain = find_loader_chain_info(pnext_of(p_create_info), LOADER_DEVICE_CREATE_INFO_STYPE);
    if chain.is_null() {
        log("vkCreateDevice: no VkLayerDeviceCreateInfo on the pNext chain");
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let link = (*chain).u.p_layer_info as *const VkLayerDeviceLink;
    if link.is_null() {
        log("vkCreateDevice: null device layer link");
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    let next_gipa = (*link).pfn_next_get_instance_proc_addr;
    let next_gdpa = (*link).pfn_next_get_device_proc_addr;

    // Advance the loader chain link for the layer below us.
    (*chain).u.p_layer_info = (*link).p_next as *const c_void;

    let next_create =
        match resolve_instance_fn::<FnCreateDevice>(next_gipa, vk::Instance::null(), b"vkCreateDevice\0") {
            Some(f) => f,
            None => {
                log("vkCreateDevice: next vkCreateDevice not found");
                return VK_ERROR_INITIALIZATION_FAILED;
            }
        };

    let res = next_create(physical_device, p_create_info, p_allocator, p_device);
    if res != VK_SUCCESS || p_device.is_null() {
        return res;
    }
    let device = *p_device;
    if device.is_null() {
        return res;
    }

    // Registering must never take the application down: swallow panics here.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        register_device(device, physical_device, p_create_info, next_gipa, next_gdpa);
    }));
    if r.is_err() {
        log("vkCreateDevice: panic while registering device state (device still created)");
    }
    res
}

unsafe fn register_device(
    device: vk::Device,
    physical_device: vk::PhysicalDevice,
    p_create_info: *const c_void,
    next_gipa: PfnGetInstanceProcAddr,
    next_gdpa: PfnGetDeviceProcAddr,
) {
    let mut state = DeviceState {
        device,
        physical_device,
        next_gipa,
        next_gdpa,
        queue: vk::Queue::null(),
        queue_family: 0,
        fns: None,
        fns_failed: false,
        present_chain: None,
        present_chain_failed: false,
        swapchains: HashMap::new(),
        pipe: None,
        failed: false,
        frames: 0,
        last_mode: 0,
    };

    // ---------------------------------------------------------- queue families
    let mut families: Vec<(u32, u32)> = Vec::new();
    let create_info: &vk::DeviceCreateInfo = &*(p_create_info as *const vk::DeviceCreateInfo);
    if !create_info.p_queue_create_infos.is_null() {
        for i in 0..create_info.queue_create_info_count as usize {
            let qci: &vk::DeviceQueueCreateInfo = &*create_info.p_queue_create_infos.add(i);
            families.push((qci.queue_family_index, qci.queue_count));
        }
    }

    let queue_family_props = query_queue_family_props(next_gipa, physical_device);

    // Prefer a queue family with the GRAPHICS bit (it also supports transfer).
    let mut chosen_family: Option<u32> = None;
    if let Some(props) = queue_family_props.as_ref() {
        for (family, _count) in families.iter() {
            let idx = *family as usize;
            if idx < props.len() && props[idx].queue_flags.contains(vk::QueueFlags::GRAPHICS) {
                chosen_family = Some(*family);
                break;
            }
        }
    }
    if chosen_family.is_none() {
        chosen_family = families.first().map(|(f, _)| *f);
    }
    let queue_family = chosen_family.unwrap_or(0);
    state.queue_family = queue_family;

    // ---------------------------------------------------------------- queues
    let get_queue = resolve_device_fn::<FnGetDeviceQueue>(next_gdpa, device, b"vkGetDeviceQueue\0");
    let mut created_queues: Vec<(vk::Queue, u32)> = Vec::new();
    if let Some(get_queue) = get_queue {
        for (family, count) in families.iter() {
            for index in 0..*count {
                let mut queue = vk::Queue::null();
                get_queue(device, *family, index, &mut queue);
                if !queue.is_null() {
                    created_queues.push((queue, *family));
                    if state.queue.is_null() && *family == queue_family {
                        state.queue = queue;
                    }
                    lock(queues()).insert(queue.as_raw(), (device.as_raw(), *family));
                }
            }
        }
    }
    if state.queue.is_null() {
        // Fallback: first queue we could obtain, keeping family consistent.
        if let Some((queue, family)) = created_queues.first().copied() {
            state.queue = queue;
            state.queue_family = family;
        }
    }

    ensure_mem_props(next_gipa, physical_device);

    let queue_raw = state.queue.as_raw();
    let family = state.queue_family;
    lock(devices()).insert(device.as_raw(), state);
    *lock(&LAST_CHAIN) = Some((device.as_raw(), next_gdpa));

    logf!(
        "vkCreateDevice: registered device 0x{:x}, physical device 0x{:x}, queue family {}, queue 0x{:x}",
        device.as_raw(),
        physical_device.as_raw(),
        family,
        queue_raw
    );
}

unsafe fn query_queue_family_props(
    next_gipa: PfnGetInstanceProcAddr,
    physical_device: vk::PhysicalDevice,
) -> Option<Vec<vk::QueueFamilyProperties>> {
    let instance = instance_handle();
    if instance.is_null() {
        return None;
    }
    let f = resolve_instance_fn::<FnGetPhysicalDeviceQueueFamilyProperties>(
        next_gipa,
        instance,
        b"vkGetPhysicalDeviceQueueFamilyProperties\0",
    )?;
    let mut count: u32 = 0;
    f(physical_device, &mut count, std::ptr::null_mut());
    if count == 0 || count > 64 {
        return None;
    }
    let mut props: Vec<vk::QueueFamilyProperties> = Vec::with_capacity(count as usize);
    for _ in 0..count {
        props.push(std::mem::zeroed());
    }
    f(physical_device, &mut count, props.as_mut_ptr() as *mut c_void);
    if count as usize > props.len() {
        return None;
    }
    props.truncate(count as usize);
    Some(props)
}

unsafe fn ensure_mem_props(next_gipa: PfnGetInstanceProcAddr, physical_device: vk::PhysicalDevice) {
    if lock(&MEM_PROPS).is_some() {
        return;
    }
    let instance = instance_handle();
    if instance.is_null() {
        return;
    }
    let f = match resolve_instance_fn::<FnGetPhysicalDeviceMemoryProperties>(
        next_gipa,
        instance,
        b"vkGetPhysicalDeviceMemoryProperties\0",
    ) {
        Some(f) => f,
        None => return,
    };
    let mut props: vk::PhysicalDeviceMemoryProperties = std::mem::zeroed();
    f(physical_device, &mut props as *mut _ as *mut c_void);
    if props.memory_type_count == 0 || props.memory_type_count > 32 {
        return;
    }
    if settings().debug {
        for i in 0..props.memory_type_count.min(32) as usize {
            let mt = props.memory_types[i];
            logf!(
                "overlay: memory type {}: flags 0x{:x}, heap {}",
                i,
                mt.property_flags.as_raw(),
                mt.heap_index
            );
        }
    }
    *lock(&MEM_PROPS) = Some(props);
}

// ------------------------------------------------------------ vkCreateSwapchain

unsafe fn create_swapchain_inner(
    device: vk::Device,
    p_create_info: *const c_void,
    p_allocator: *const c_void,
    p_swapchain: *mut vk::SwapchainKHR,
) -> i32 {
    let next = match gdpa_for_device(device) {
        Some(g) => match resolve_device_fn::<FnCreateSwapchain>(g, device, b"vkCreateSwapchainKHR\0") {
            Some(f) => f,
            None => {
                log("vkCreateSwapchainKHR: next function not found");
                return VK_ERROR_INITIALIZATION_FAILED;
            }
        },
        None => {
            log("vkCreateSwapchainKHR: no device chain available");
            return VK_ERROR_INITIALIZATION_FAILED;
        }
    };

    if p_create_info.is_null() || p_swapchain.is_null() || settings().disabled {
        return next(device, p_create_info, p_allocator, p_swapchain);
    }

    let orig: &vk::SwapchainCreateInfoKHR = &*(p_create_info as *const vk::SwapchainCreateInfoKHR);
    let mut info = *orig;
    let extra = vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC;
    if !info.image_usage.contains(extra) {
        info.image_usage = info.image_usage | extra;
    }
    let res = next(device, &info as *const _ as *const c_void, p_allocator, p_swapchain);
    if res != VK_SUCCESS {
        // Be defensive: if the requested transfer usage upsets the driver, try
        // again with the application's original create info.
        logf!(
            "vkCreateSwapchainKHR: create with transfer usage failed ({}); retrying original",
            res
        );
        let res2 = next(device, p_create_info, p_allocator, p_swapchain);
        if res2 == VK_SUCCESS {
            record_swapchain(device, *p_swapchain, orig, false);
        }
        return res2;
    }
    record_swapchain(device, *p_swapchain, &info, true);
    res
}

unsafe fn record_swapchain(
    device: vk::Device,
    swapchain: vk::SwapchainKHR,
    info: &vk::SwapchainCreateInfoKHR,
    transfer_usage: bool,
) {
    if swapchain.is_null() {
        return;
    }
    let format = info.image_format;
    let extent = info.image_extent;
    let supported = format == vk::Format::B8G8R8A8_UNORM
        || format == vk::Format::B8G8R8A8_SRGB
        || format == vk::Format::R8G8B8A8_UNORM
        || format == vk::Format::R8G8B8A8_SRGB;

    let mut g = lock(devices());
    let Some(state) = g.get_mut(&device.as_raw()) else {
        log("record_swapchain: device not registered");
        return;
    };
    state.swapchains.insert(
        swapchain.as_raw(),
        SwapchainState {
            format,
            extent_w: extent.width,
            extent_h: extent.height,
            images: Vec::new(),
            images_queried: false,
            enabled: supported && transfer_usage,
        },
    );
    logf!(
        "vkCreateSwapchainKHR: recorded swapchain 0x{:x}, {}x{}, format supported = {}",
        swapchain.as_raw(),
        extent.width,
        extent.height,
        supported
    );
}

// ---------------------------------------------------------------- queue present

unsafe fn present_chain_for(queue: vk::Queue, p_present_info: *const c_void) -> Option<FnQueuePresent> {
    let queue_raw = queue.as_raw();
    let mut dev_raw: Option<u64> = None;
    if !p_present_info.is_null() {
        let info: &vk::PresentInfoKHR = &*(p_present_info as *const vk::PresentInfoKHR);
        if info.swapchain_count > 0 && !info.p_swapchains.is_null() {
            dev_raw = device_for_swapchain((*info.p_swapchains).as_raw());
        }
    }
    if dev_raw.is_none() {
        dev_raw = lock(queues()).get(&queue_raw).map(|(dev, _family)| *dev);
    }
    if let Some(raw) = dev_raw {
        {
            let mut g = lock(devices());
            if let Some(s) = g.get_mut(&raw) {
                if let Some(f) = s.present_chain {
                    return Some(f);
                }
                if !s.present_chain_failed {
                    match resolve_device_fn::<FnQueuePresent>(s.next_gdpa, s.device, b"vkQueuePresentKHR\0") {
                        Some(f) => {
                            s.present_chain = Some(f);
                            return Some(f);
                        }
                        None => {
                            s.present_chain_failed = true;
                        }
                    }
                }
            }
        }
    }
    let last = *lock(&LAST_CHAIN);
    if let Some((dev, gdpa)) = last {
        let dev_handle = vk::Device::from_raw(dev);
        return resolve_device_fn::<FnQueuePresent>(gdpa, dev_handle, b"vkQueuePresentKHR\0");
    }
    None
}

unsafe fn try_overlay(queue: vk::Queue, p_present_info: *const c_void) {
    if p_present_info.is_null() {
        return;
    }
    let info: &vk::PresentInfoKHR = &*(p_present_info as *const vk::PresentInfoKHR);
    if info.swapchain_count == 0 || info.p_swapchains.is_null() || info.p_image_indices.is_null() {
        return;
    }
    let sc_raw = (*info.p_swapchains).as_raw();
    let image_index = *info.p_image_indices as usize;

    let Some(dev_raw) = device_for_swapchain(sc_raw) else {
        return;
    };
    let mut guard = lock(devices());
    let Some(state) = guard.get_mut(&dev_raw) else {
        return;
    };
    if state.failed {
        return;
    }
    let (format, extent_w, extent_h) = {
        let Some(scs) = state.swapchains.get(&sc_raw) else {
            return;
        };
        if !scs.enabled || scs.extent_w == 0 || scs.extent_h == 0 {
            return;
        }
        (scs.format, scs.extent_w, scs.extent_h)
    };

    // Menu closed: the overlay costs nothing at all this frame.
    let st = ui_state();
    if !st.visible {
        return;
    }

    let Some(fns) = ensure_fns(state) else {
        return;
    };
    if !ensure_swapchain_images(state, sc_raw, fns) {
        return;
    }
    let image = {
        let Some(scs) = state.swapchains.get(&sc_raw) else {
            return;
        };
        match scs.images.get(image_index) {
            Some(img) => *img,
            None => return,
        }
    };
    if image.is_null() {
        return;
    }
    let image_count = {
        let Some(scs) = state.swapchains.get(&sc_raw) else {
            return;
        };
        (scs.images.len() as u32).max(2)
    };

    // Publish request (never renders on this thread); returns the newest frame
    // the render worker has finished, if any.
    let Some(ui) = request_ui_frame(&st, extent_w as usize, extent_h as usize) else {
        return;
    };

    state.frames += 1;
    let frame = state.frames;
    let ok = draw_overlay(state, &fns, image, extent_w, extent_h, format, queue, image_count, ui);
    if !ok {
        state.failed = true;
        logf!("device 0x{:x}: overlay disabled after a frame failure", dev_raw);
    } else if frame == 1 || frame % 300 == 0 {
        logf!(
            "device 0x{:x}: overlay frame {} drawn into swapchain 0x{:x} ({}x{}), queue 0x{:x}",
            dev_raw,
            frame,
            sc_raw,
            extent_w,
            extent_h,
            queue.as_raw()
        );
    }
}

fn ensure_fns(state: &mut DeviceState) -> Option<DeviceFns> {
    if let Some(f) = state.fns {
        return Some(f);
    }
    if state.fns_failed {
        return None;
    }
    match unsafe { resolve_device_fns(state.next_gdpa, state.device) } {
        Some(f) => {
            state.fns = Some(f);
            Some(f)
        }
        None => {
            state.fns_failed = true;
            log("overlay: could not resolve required device functions; overlay disabled");
            None
        }
    }
}

unsafe fn resolve_device_fns(gdpa: PfnGetDeviceProcAddr, device: vk::Device) -> Option<DeviceFns> {
    Some(DeviceFns {
        get_swapchain_images: resolve_device_fn(gdpa, device, b"vkGetSwapchainImagesKHR\0")?,
        create_command_pool: resolve_device_fn(gdpa, device, b"vkCreateCommandPool\0")?,
        destroy_command_pool: resolve_device_fn(gdpa, device, b"vkDestroyCommandPool\0")?,
        allocate_command_buffers: resolve_device_fn(gdpa, device, b"vkAllocateCommandBuffers\0")?,
        reset_command_pool: resolve_device_fn(gdpa, device, b"vkResetCommandPool\0")?,
        begin_command_buffer: resolve_device_fn(gdpa, device, b"vkBeginCommandBuffer\0")?,
        end_command_buffer: resolve_device_fn(gdpa, device, b"vkEndCommandBuffer\0")?,
        cmd_pipeline_barrier: resolve_device_fn(gdpa, device, b"vkCmdPipelineBarrier\0")?,
        cmd_copy_buffer_to_image: resolve_device_fn(gdpa, device, b"vkCmdCopyBufferToImage\0")?,
        cmd_copy_image_to_buffer: resolve_device_fn(gdpa, device, b"vkCmdCopyImageToBuffer\0")?,
        queue_submit: resolve_device_fn(gdpa, device, b"vkQueueSubmit\0")?,
        queue_wait_idle: resolve_device_fn(gdpa, device, b"vkQueueWaitIdle\0")?,
        create_fence: resolve_device_fn(gdpa, device, b"vkCreateFence\0")?,
        destroy_fence: resolve_device_fn(gdpa, device, b"vkDestroyFence\0")?,
        wait_for_fences: resolve_device_fn(gdpa, device, b"vkWaitForFences\0")?,
        reset_fences: resolve_device_fn(gdpa, device, b"vkResetFences\0")?,
        reset_command_buffer: resolve_device_fn(gdpa, device, b"vkResetCommandBuffer\0")?,
        create_buffer: resolve_device_fn(gdpa, device, b"vkCreateBuffer\0")?,
        get_buffer_memory_requirements: resolve_device_fn(gdpa, device, b"vkGetBufferMemoryRequirements\0")?,
        allocate_memory: resolve_device_fn(gdpa, device, b"vkAllocateMemory\0")?,
        bind_buffer_memory: resolve_device_fn(gdpa, device, b"vkBindBufferMemory\0")?,
        map_memory: resolve_device_fn(gdpa, device, b"vkMapMemory\0")?,
        unmap_memory: resolve_device_fn(gdpa, device, b"vkUnmapMemory\0")?,
        destroy_buffer: resolve_device_fn(gdpa, device, b"vkDestroyBuffer\0")?,
        free_memory: resolve_device_fn(gdpa, device, b"vkFreeMemory\0")?,
        get_device_queue: resolve_device_fn(gdpa, device, b"vkGetDeviceQueue\0")?,
    })
}

fn ensure_swapchain_images(state: &mut DeviceState, sc_raw: u64, fns: DeviceFns) -> bool {
    {
        let Some(scs) = state.swapchains.get_mut(&sc_raw) else {
            return false;
        };
        if !scs.images.is_empty() {
            return true;
        }
        if scs.images_queried {
            return false;
        }
        scs.images_queried = true;
    }
    let swapchain = vk::SwapchainKHR::from_raw(sc_raw);
    let mut count: u32 = 0;
    let device = state.device;
    let r = unsafe { (fns.get_swapchain_images)(device, swapchain, &mut count, std::ptr::null_mut()) };
    if r != VK_SUCCESS || count == 0 || count > 64 {
        logf!("overlay: vkGetSwapchainImagesKHR failed ({}) or bad count {}", r, count);
        if let Some(scs) = state.swapchains.get_mut(&sc_raw) {
            scs.enabled = false;
        }
        return false;
    }
    let mut images: Vec<vk::Image> = Vec::with_capacity(count as usize);
    for _ in 0..count {
        images.push(vk::Image::null());
    }
    let r2 = unsafe { (fns.get_swapchain_images)(device, swapchain, &mut count, images.as_mut_ptr()) };
    if r2 != VK_SUCCESS || count as usize > images.len() {
        logf!("overlay: second vkGetSwapchainImagesKHR failed ({})", r2);
        if let Some(scs) = state.swapchains.get_mut(&sc_raw) {
            scs.enabled = false;
        }
        return false;
    }
    images.truncate(count as usize);
    if let Some(scs) = state.swapchains.get_mut(&sc_raw) {
        scs.images = images;
    }
    true
}

// ----------------------------------------------------------------- resources

unsafe fn create_staging(device: vk::Device, f: &DeviceFns, size: u64) -> Option<StagingBuffer> {
    if size == 0 {
        return None;
    }
    let buffer_info = vk::BufferCreateInfo::default()
        .size(size)
        .usage(vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let mut buffer = vk::Buffer::null();
    let r = (f.create_buffer)(
        device,
        &buffer_info as *const _ as *const c_void,
        std::ptr::null(),
        &mut buffer,
    );
    if r != VK_SUCCESS || buffer.is_null() {
        logf!("overlay: vkCreateBuffer failed ({})", r);
        return None;
    }

    let mut reqs: vk::MemoryRequirements = std::mem::zeroed();
    (f.get_buffer_memory_requirements)(device, buffer, &mut reqs as *mut _ as *mut c_void);

    let memory_type = {
        let props = *lock(&MEM_PROPS);
        match props {
            Some(p) => find_host_mem_type(&p, reqs.memory_type_bits),
            None => None,
        }
    };
    let Some(memory_type) = memory_type else {
        log("overlay: no HOST_VISIBLE|HOST_COHERENT memory type available");
        (f.destroy_buffer)(device, buffer, std::ptr::null());
        return None;
    };

    let alloc_info = vk::MemoryAllocateInfo::default()
        .allocation_size(reqs.size)
        .memory_type_index(memory_type);
    let mut memory = vk::DeviceMemory::null();
    let r = (f.allocate_memory)(
        device,
        &alloc_info as *const _ as *const c_void,
        std::ptr::null(),
        &mut memory,
    );
    if r != VK_SUCCESS || memory.is_null() {
        logf!("overlay: vkAllocateMemory failed ({})", r);
        (f.destroy_buffer)(device, buffer, std::ptr::null());
        return None;
    }
    let r = (f.bind_buffer_memory)(device, buffer, memory, 0);
    if r != VK_SUCCESS {
        logf!("overlay: vkBindBufferMemory failed ({})", r);
        (f.free_memory)(device, memory, std::ptr::null());
        (f.destroy_buffer)(device, buffer, std::ptr::null());
        return None;
    }
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let r = (f.map_memory)(device, memory, 0, reqs.size, vk::MemoryMapFlags::empty(), &mut ptr);
    if r != VK_SUCCESS || ptr.is_null() {
        logf!("overlay: vkMapMemory failed ({})", r);
        (f.free_memory)(device, memory, std::ptr::null());
        (f.destroy_buffer)(device, buffer, std::ptr::null());
        return None;
    }
    logf!("overlay: staging buffer uses memory type {} (size {})", memory_type, reqs.size);
    Some(StagingBuffer {
        buffer,
        memory,
        mapped: ptr as usize,
        size,
    })
}

unsafe fn destroy_staging(device: vk::Device, f: &DeviceFns, staging: StagingBuffer) {
    if staging.mapped != 0 {
        (f.unmap_memory)(device, staging.memory);
    }
    if !staging.buffer.is_null() {
        (f.destroy_buffer)(device, staging.buffer, std::ptr::null());
    }
    if !staging.memory.is_null() {
        (f.free_memory)(device, staging.memory, std::ptr::null());
    }
}

fn find_host_mem_type(props: &vk::PhysicalDeviceMemoryProperties, bits: u32) -> Option<u32> {
    let need = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    let count = props.memory_type_count.min(32);
    // Prefer host-cached coherent memory: the CPU reads the copy-in staging
    // buffer and read-modify-writes it during the alpha blend, which is very slow
    // on write-combined (device-local BAR) host-visible memory.
    let cached = need | vk::MemoryPropertyFlags::HOST_CACHED;
    for i in 0..count as usize {
        if (bits & (1u32 << i)) == 0 {
            continue;
        }
        if props.memory_types[i].property_flags.contains(cached) {
            return Some(i as u32);
        }
    }
    for i in 0..count as usize {
        if (bits & (1u32 << i)) == 0 {
            continue;
        }
        if props.memory_types[i].property_flags.contains(need) {
            return Some(i as u32);
        }
    }
    None
}

// ------------------------------------------------------------------ final draw

unsafe fn image_barrier(
    f: &DeviceFns,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
    src_stage: vk::PipelineStageFlags,
    src_access: vk::AccessFlags,
    dst_stage: vk::PipelineStageFlags,
    dst_access: vk::AccessFlags,
) {
    let subresource = vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .base_mip_level(0)
        .level_count(1)
        .base_array_layer(0)
        .layer_count(1);
    let barrier = vk::ImageMemoryBarrier::default()
        .src_access_mask(src_access)
        .dst_access_mask(dst_access)
        .old_layout(old_layout)
        .new_layout(new_layout)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(subresource);
    (f.cmd_pipeline_barrier)(
        cmd,
        src_stage,
        dst_stage,
        vk::DependencyFlags::empty(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        1,
        &barrier as *const _ as *const c_void,
    );
}

// ------------------------------------------------------------ overlay timing

static OVERLAY_FRAMES: AtomicU64 = AtomicU64::new(0);
static T_UPLOAD: AtomicU64 = AtomicU64::new(0);
static T_COPY_IN: AtomicU64 = AtomicU64::new(0);
static T_BLEND: AtomicU64 = AtomicU64::new(0);
static T_COPY_OUT: AtomicU64 = AtomicU64::new(0);
static T_TOTAL: AtomicU64 = AtomicU64::new(0);
static UI_RENDER_COUNT: AtomicU64 = AtomicU64::new(0);
static UI_RENDER_US: AtomicU64 = AtomicU64::new(0);

fn note_ui_render(elapsed: std::time::Duration) {
    UI_RENDER_COUNT.fetch_add(1, Ordering::Relaxed);
    UI_RENDER_US.fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
}

fn log_frame_timings(
    mode_alpha: bool,
    upload_us: u64,
    copy_in_us: u64,
    blend_us: u64,
    copy_out_us: u64,
    total_us: u64,
) {
    T_UPLOAD.fetch_add(upload_us, Ordering::Relaxed);
    T_COPY_IN.fetch_add(copy_in_us, Ordering::Relaxed);
    T_BLEND.fetch_add(blend_us, Ordering::Relaxed);
    T_COPY_OUT.fetch_add(copy_out_us, Ordering::Relaxed);
    T_TOTAL.fetch_add(total_us, Ordering::Relaxed);
    let n = OVERLAY_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    if n % 60 != 0 {
        return;
    }
    let to_ms = |value: u64| value as f64 / 60.0 / 1000.0;
    let d_upload = to_ms(T_UPLOAD.swap(0, Ordering::Relaxed));
    let d_in = to_ms(T_COPY_IN.swap(0, Ordering::Relaxed));
    let d_blend = to_ms(T_BLEND.swap(0, Ordering::Relaxed));
    let d_out = to_ms(T_COPY_OUT.swap(0, Ordering::Relaxed));
    let d_total = to_ms(T_TOTAL.swap(0, Ordering::Relaxed));
    let renders = UI_RENDER_COUNT.swap(0, Ordering::Relaxed);
    let render_us = UI_RENDER_US.swap(0, Ordering::Relaxed);
    let render_avg = if renders > 0 {
        render_us as f64 / renders as f64 / 1000.0
    } else {
        0.0
    };
    let render_per_frame = render_us as f64 / 60.0 / 1000.0;
    log(&format!(
        "overlay timing (avg of 60): mode {}, upload {:.2} ms, copy_in {:.2} ms, blend {:.2} ms, copy_out {:.2} ms, total {:.2} ms | ui_render {} x {:.1} ms = {:.2} ms/frame",
        if mode_alpha { "ALPHA" } else { "OPAQUE" },
        d_upload,
        d_in,
        d_blend,
        d_out,
        d_total,
        renders,
        render_avg,
        render_per_frame
    ));
}

// ------------------------------------------------------- async UI rendering
//
// The software menu renderer costs milliseconds, so it NEVER runs on the
// present thread.  A request carries a monotonically increasing generation; the
// worker renders the newest request into a frame-sized BGRA buffer and
// publishes it.  The present path simply uploads the published panel into
// whichever ring slot it is about to use (one memcpy per slot per generation,
// only when that slot is stale), so a cache miss costs the present thread
// nothing and the new menu appears one frame later.

struct RenderJob {
    generation: u64,
    state: render::UiState,
    width: usize,
    height: usize,
}

struct UiPublished {
    generation: u64,
    width: usize,
    height: usize,
    rect: (u32, u32, u32, u32),
    pixels: Vec<u8>,
    opaque: bool,
    render_ms: f64,
}

#[derive(Clone, Copy)]
struct UiMeta {
    generation: u64,
    width: usize,
    height: usize,
    rect: (u32, u32, u32, u32),
    opaque: bool,
}

struct UiRequestState {
    last_key: Option<u64>,
    requested_generation: u64,
    window: (usize, usize),
}

static RENDER_JOB: Mutex<Option<RenderJob>> = Mutex::new(None);
static RENDER_WAKE: Condvar = Condvar::new();
static UI_PUBLISHED: Mutex<Option<UiPublished>> = Mutex::new(None);
static UI_REQUEST: Mutex<Option<UiRequestState>> = Mutex::new(None);
static UI_THREAD: OnceLock<bool> = OnceLock::new();

fn clone_ui_state(st: &render::UiState) -> render::UiState {
    render::UiState {
        cat: st.cat,
        sel: st.sel,
        scroll: st.scroll,
        cats: st.cats.clone(),
        items: st.items.clone(),
        msg: st.msg.clone(),
        ok: st.ok,
        status: st.status.clone(),
        visible: st.visible,
        t_ms: st.t_ms,
    }
}

fn panel_rect_fully_opaque(pixels: &[u8], frame_w: usize, rect: (u32, u32, u32, u32)) -> bool {
    let (rx, ry, rw, rh) = (
        rect.0 as usize,
        rect.1 as usize,
        rect.2 as usize,
        rect.3 as usize,
    );
    if rw == 0 || rh == 0 {
        return false;
    }
    for y in 0..rh {
        let row = (ry + y) * frame_w + rx;
        for x in 0..rw {
            let index = (row + x) * 4 + 3;
            if index >= pixels.len() || pixels[index] != 255 {
                return false;
            }
        }
    }
    true
}

fn render_job_now(job: &RenderJob, scratch: &mut Vec<u8>) -> Option<UiPublished> {
    let need = job.width.checked_mul(job.height)?.checked_mul(4)?;
    if scratch.len() != need {
        scratch.clear();
        scratch.resize(need, 0);
    }
    let started = std::time::Instant::now();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        render::render(&mut scratch[..], job.width, job.height, &job.state);
    }))
    .is_err();
    let render_ms = started.elapsed().as_secs_f64() * 1000.0;
    if panicked {
        log("overlay: UI render worker caught a panic; keeping previous frame");
        return None;
    }
    let (rx, ry, rw, rh) = panel_rect(job.width as u32, job.height as u32);
    let rect = (rx, ry, rw, rh);
    let opaque = panel_rect_fully_opaque(&scratch[..], job.width, rect);
    note_ui_render(started.elapsed());
    logf!(
        "overlay: rendered UI generation {} ({}x{}, panel {}x{} at {},{} opaque={} {:.2} ms)",
        job.generation,
        job.width,
        job.height,
        rw,
        rh,
        rx,
        ry,
        opaque,
        render_ms
    );
    Some(UiPublished {
        generation: job.generation,
        width: job.width,
        height: job.height,
        rect,
        pixels: std::mem::take(scratch),
        opaque,
        render_ms,
    })
}

fn render_worker() {
    let mut scratch: Vec<u8> = Vec::new();
    loop {
        let job = {
            let mut guard = lock(&RENDER_JOB);
            while guard.is_none() {
                guard = match RENDER_WAKE.wait(guard) {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
            match guard.take() {
                Some(job) => job,
                None => continue,
            }
        };
        if let Some(published) = render_job_now(&job, &mut scratch) {
            *lock(&UI_PUBLISHED) = Some(published);
        }
    }
}

fn ensure_render_thread() -> bool {
    *UI_THREAD.get_or_init(|| {
        match std::thread::Builder::new()
            .name("250cc-ui-render".to_string())
            .spawn(render_worker)
        {
            Ok(_handle) => true,
            Err(err) => {
                logf!("overlay: could not spawn UI render thread: {}", err);
                false
            }
        }
    })
}

fn request_ui_frame(st: &render::UiState, width: usize, height: usize) -> Option<UiMeta> {
    let key = ui_key(st);
    let job = {
        let mut guard = lock(&UI_REQUEST);
        let request = guard.get_or_insert(UiRequestState {
            last_key: None,
            requested_generation: 0,
            window: (0, 0),
        });
        if request.last_key == Some(key) && request.window == (width, height) {
            None
        } else {
            request.last_key = Some(key);
            request.window = (width, height);
            request.requested_generation += 1;
            Some(RenderJob {
                generation: request.requested_generation,
                state: clone_ui_state(st),
                width,
                height,
            })
        }
    };
    if let Some(job) = job {
        if ensure_render_thread() {
            *lock(&RENDER_JOB) = Some(job);
            RENDER_WAKE.notify_one();
        } else {
            // Extremely unlikely fallback: render once synchronously instead of
            // never showing the menu at all.
            let mut scratch: Vec<u8> = Vec::new();
            if let Some(published) = render_job_now(&job, &mut scratch) {
                *lock(&UI_PUBLISHED) = Some(published);
            }
        }
    }
    let guard = lock(&UI_PUBLISHED);
    guard.as_ref().map(|published| UiMeta {
        generation: published.generation,
        width: published.width,
        height: published.height,
        rect: published.rect,
        opaque: published.opaque,
    })
}

fn with_published<R>(generation: u64, f: impl FnOnce(&UiPublished) -> R) -> Option<R> {
    let guard = lock(&UI_PUBLISHED);
    match guard.as_ref() {
        Some(published) if published.generation == generation => Some(f(published)),
        _ => None,
    }
}

// ------------------------------------------------------------ menu state/key

static UI_START: OnceLock<std::time::Instant> = OnceLock::new();

fn now_ms() -> u64 {
    UI_START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Hash of everything that changes the rendered pixels; t_ms is excluded so an
/// idle menu never re-renders.  Status text (game clock) is included: those
/// re-renders are cheap because they happen on the render worker, not here.
fn ui_key(st: &render::UiState) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    st.cat.hash(&mut h);
    st.sel.hash(&mut h);
    st.scroll.hash(&mut h);
    st.ok.hash(&mut h);
    st.visible.hash(&mut h);
    st.cats.hash(&mut h);
    st.items.hash(&mut h);
    st.msg.hash(&mut h);
    st.status.hash(&mut h);
    h.finish()
}

fn ui_state() -> render::UiState {
    let t0 = *UI_START.get_or_init(std::time::Instant::now);
    let mut st = render::UiState {
        cat: 0,
        sel: 0,
        scroll: 0,
        cats: vec![
            "SELF".into(),
            "TELEPORT".into(),
            "WEAPONS".into(),
            "WORLD".into(),
            "VEHICLES".into(),
            "WEATHER".into(),
            "ANIMS".into(),
            "EXTRA".into(),
            "CAMERA".into(),
            "CHAOS".into(),
            "MODELS".into(),
            "SETTINGS".into(),
        ],
        items: vec![
            "God mode ON".into(),
            "Infinite health".into(),
            "Infinite stamina".into(),
            "Never wanted".into(),
            "Heal + armour refill".into(),
            "Refill focus".into(),
        ],
        msg: String::new(),
        ok: true,
        status: "21:53  -  VICE250".into(),
        visible: true,
        t_ms: t0.elapsed().as_millis() as u64,
    };
    if let Ok(text) = std::fs::read_to_string(&settings().state_path) {
        for line in text.lines() {
            let Some((k, v)) = line.split_once(' ') else {
                continue;
            };
            let v = v.trim();
            match k {
                "visible" => st.visible = v == "1",
                "cat" => st.cat = v.parse().unwrap_or(st.cat),
                "sel" => st.sel = v.parse().unwrap_or(st.sel),
                "scroll" => st.scroll = v.parse().unwrap_or(st.scroll),
                "ok" => st.ok = v == "1",
                "msg" => st.msg = v.to_string(),
                "status" => st.status = v.to_string(),
                "cats" if !v.is_empty() => st.cats = v.split('|').map(str::to_string).collect(),
                "items" if !v.is_empty() => st.items = v.split('|').map(str::to_string).collect(),
                _ => {}
            }
        }
    }
    st
}

// ------------------------------------------------------ ring pipeline (fences)
//
// One command buffer + one fence per direction per slot.  The opaque path uses
// only cmd_out/fence_out (single copy, no read-back); the alpha path also uses
// cmd_in/fence_in for the read-back.  Slots are ring-buffered so the CPU can run
// ahead of the GPU; every wait is on a fence that is depth frames old.

struct PipeSlot {
    cmd_in: vk::CommandBuffer,
    cmd_out: vk::CommandBuffer,
    fence_in: vk::Fence,
    fence_out: vk::Fence,
    staging: Option<StagingBuffer>,
    uploaded_generation: u64,
    uploaded_rgba: bool,
}

struct PresentPipeline {
    queue: vk::Queue,
    family: u32,
    pool: vk::CommandPool,
    slots: Vec<PipeSlot>,
    depth: usize,
    rect_w: u32,
    rect_h: u32,
    started: bool,
    frames: u64,
}

unsafe fn destroy_pipeline(device: vk::Device, f: &DeviceFns, pipeline: PresentPipeline) {
    if pipeline.started {
        let _ = (f.queue_wait_idle)(pipeline.queue);
    }
    for slot in pipeline.slots.into_iter() {
        if let Some(staging) = slot.staging {
            destroy_staging(device, f, staging);
        }
        if !slot.fence_in.is_null() {
            (f.destroy_fence)(device, slot.fence_in, std::ptr::null());
        }
        if !slot.fence_out.is_null() {
            (f.destroy_fence)(device, slot.fence_out, std::ptr::null());
        }
    }
    if !pipeline.pool.is_null() {
        (f.destroy_command_pool)(device, pipeline.pool, std::ptr::null());
    }
}

unsafe fn create_pipeline(
    device: vk::Device,
    f: &DeviceFns,
    queue: vk::Queue,
    family: u32,
    rect_w: u32,
    rect_h: u32,
    depth: usize,
) -> Option<PresentPipeline> {
    let depth = depth.clamp(3, 8);
    let bytes = rect_w as u64 * rect_h as u64 * 4u64;
    let mut pipeline = PresentPipeline {
        queue,
        family,
        pool: vk::CommandPool::null(),
        slots: Vec::with_capacity(depth),
        depth,
        rect_w,
        rect_h,
        started: false,
        frames: 0,
    };

    let pool_info = vk::CommandPoolCreateInfo::default()
        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
        .queue_family_index(family);
    let r = (f.create_command_pool)(
        device,
        &pool_info as *const _ as *const c_void,
        std::ptr::null(),
        &mut pipeline.pool,
    );
    if r != VK_SUCCESS || pipeline.pool.is_null() {
        logf!("overlay: vkCreateCommandPool failed (pipeline, {})", r);
        return None;
    }

    let alloc_info = vk::CommandBufferAllocateInfo::default()
        .command_pool(pipeline.pool)
        .level(vk::CommandBufferLevel::PRIMARY)
        .command_buffer_count((depth * 2) as u32);
    let mut cmds = vec![vk::CommandBuffer::null(); depth * 2];
    let r = (f.allocate_command_buffers)(
        device,
        &alloc_info as *const _ as *const c_void,
        cmds.as_mut_ptr(),
    );
    if r != VK_SUCCESS {
        logf!("overlay: vkAllocateCommandBuffers failed (pipeline, {})", r);
        destroy_pipeline(device, f, pipeline);
        return None;
    }

    let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
    for slot_index in 0..depth {
        let mut fence_in = vk::Fence::null();
        let mut fence_out = vk::Fence::null();
        let r = (f.create_fence)(
            device,
            &fence_info as *const _ as *const c_void,
            std::ptr::null(),
            &mut fence_in,
        );
        if r != VK_SUCCESS {
            logf!("overlay: vkCreateFence failed ({})", r);
            destroy_pipeline(device, f, pipeline);
            return None;
        }
        let r = (f.create_fence)(
            device,
            &fence_info as *const _ as *const c_void,
            std::ptr::null(),
            &mut fence_out,
        );
        if r != VK_SUCCESS {
            (f.destroy_fence)(device, fence_in, std::ptr::null());
            logf!("overlay: vkCreateFence failed ({})", r);
            destroy_pipeline(device, f, pipeline);
            return None;
        }
        let staging = match create_staging(device, f, bytes) {
            Some(staging) => staging,
            None => {
                (f.destroy_fence)(device, fence_in, std::ptr::null());
                (f.destroy_fence)(device, fence_out, std::ptr::null());
                destroy_pipeline(device, f, pipeline);
                return None;
            }
        };
        if staging.mapped != 0 {
            std::ptr::write_bytes(staging.mapped as *mut u8, 0, bytes as usize);
        }
        pipeline.slots.push(PipeSlot {
            cmd_in: cmds[slot_index * 2],
            cmd_out: cmds[slot_index * 2 + 1],
            fence_in,
            fence_out,
            staging: Some(staging),
            uploaded_generation: 0,
            uploaded_rgba: false,
        });
    }
    Some(pipeline)
}

unsafe fn ensure_pipeline(
    state: &mut DeviceState,
    f: &DeviceFns,
    queue: vk::Queue,
    family: u32,
    rect_w: u32,
    rect_h: u32,
    depth: usize,
) -> bool {
    let need_rebuild = match state.pipe.as_ref() {
        Some(pipeline) => {
            pipeline.queue.as_raw() != queue.as_raw()
                || pipeline.family != family
                || pipeline.rect_w != rect_w
                || pipeline.rect_h != rect_h
                || pipeline.depth != depth
        }
        None => true,
    };
    if !need_rebuild {
        return true;
    }
    let device = state.device;
    if let Some(old) = state.pipe.take() {
        destroy_pipeline(device, f, old);
    }
    match create_pipeline(device, f, queue, family, rect_w, rect_h, depth) {
        Some(pipeline) => {
            logf!(
                "overlay: created fence ring ({}x{} panel, depth {}, queue family {}, queue 0x{:x})",
                rect_w,
                rect_h,
                depth,
                family,
                queue.as_raw()
            );
            state.pipe = Some(pipeline);
            true
        }
        None => {
            log("overlay: could not create present pipeline; disabling overlay");
            false
        }
    }
}

fn make_copy_region(panel_x: u32, panel_y: u32, rect_w: u32, rect_h: u32) -> vk::BufferImageCopy {
    vk::BufferImageCopy::default()
        .buffer_offset(0)
        .buffer_row_length(0)
        .buffer_image_height(0)
        .image_subresource(
            vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .mip_level(0)
                .base_array_layer(0)
                .layer_count(1),
        )
        .image_offset(vk::Offset3D {
            x: panel_x as i32,
            y: panel_y as i32,
            z: 0,
        })
        .image_extent(vk::Extent3D {
            width: rect_w,
            height: rect_h,
            depth: 1,
        })
}

fn is_bgra_format(format: vk::Format) -> bool {
    format == vk::Format::B8G8R8A8_UNORM || format == vk::Format::B8G8R8A8_SRGB
}

// --------------------------------------------------------------- pixel moves

/// Copy the opaque menu panel out of the frame-sized render buffer into the
/// tightly packed ring staging buffer.  The renderer writes BGRA, so a BGRA
/// swapchain needs a plain memcpy; RGBA swapchains get a channel swap.
fn extract_panel(
    frame: &[u8],
    frame_w: usize,
    rect: (u32, u32, u32, u32),
    dst: &mut [u8],
    swap_rb: bool,
) -> bool {
    let (rx, ry, rw, rh) = (
        rect.0 as usize,
        rect.1 as usize,
        rect.2 as usize,
        rect.3 as usize,
    );
    if rw == 0 || rh == 0 || frame_w < rx + rw {
        return false;
    }
    let row_bytes = rw * 4;
    if dst.len() < row_bytes * rh {
        return false;
    }
    if !swap_rb {
        for y in 0..rh {
            let src = ((ry + y) * frame_w + rx) * 4;
            let dst_off = y * row_bytes;
            if src + row_bytes > frame.len() {
                return false;
            }
            dst[dst_off..dst_off + row_bytes].copy_from_slice(&frame[src..src + row_bytes]);
        }
    } else {
        for y in 0..rh {
            let src_row = ((ry + y) * frame_w + rx) * 4;
            let dst_row = y * row_bytes;
            for x in 0..rw {
                let s = src_row + x * 4;
                let d = dst_row + x * 4;
                if s + 4 > frame.len() {
                    return false;
                }
                dst[d] = frame[s + 2];
                dst[d + 1] = frame[s + 1];
                dst[d + 2] = frame[s];
                dst[d + 3] = frame[s + 3];
            }
        }
    }
    true
}

/// Alpha-blend the menu panel over captured pixels (alpha path only).
fn blend_panel(
    dst: &mut [u8],
    rect_w: u32,
    rect_h: u32,
    frame: &[u8],
    frame_w: usize,
    panel: (u32, u32, u32, u32),
    swap_rb: bool,
) {
    let rw = rect_w as usize;
    let rh = rect_h as usize;
    let (px, py, pw, ph) = (
        panel.0 as usize,
        panel.1 as usize,
        panel.2 as usize,
        panel.3 as usize,
    );
    let cols = rw.min(pw);
    let rows = rh.min(ph);
    let row_bytes = rw * 4;
    for y in 0..rows {
        let src_row = ((py + y) * frame_w + px) * 4;
        let dst_row = y * row_bytes;
        for x in 0..cols {
            let si = src_row + x * 4;
            if si + 4 > frame.len() {
                break;
            }
            let a = frame[si + 3] as u32;
            if a == 0 {
                continue;
            }
            let di = dst_row + x * 4;
            if di + 4 > dst.len() {
                break;
            }
            let (sr, sg, sb) = if swap_rb {
                (frame[si + 2], frame[si + 1], frame[si])
            } else {
                (frame[si], frame[si + 1], frame[si + 2])
            };
            if a >= 255 {
                dst[di] = sr;
                dst[di + 1] = sg;
                dst[di + 2] = sb;
                dst[di + 3] = 255;
            } else {
                let inv = 255 - a;
                dst[di] = blend_channel(sr, dst[di], a, inv);
                dst[di + 1] = blend_channel(sg, dst[di + 1], a, inv);
                dst[di + 2] = blend_channel(sb, dst[di + 2], a, inv);
                dst[di + 3] = 255;
            }
        }
    }
}

fn blend_channel(src: u8, dst: u8, a: u32, inv: u32) -> u8 {
    ((src as u32 * a + dst as u32 * inv + 127) / 255) as u8
}

// --------------------------------------------------------------- opaque path

/// Default path: one barrier pair + one buffer-to-image copy of the opaque
/// panel rect.  No read-back, no CPU blend, no dependence on the game's pixels.
unsafe fn draw_overlay_opaque(
    state: &mut DeviceState,
    f: &DeviceFns,
    image: vk::Image,
    extent_w: u32,
    extent_h: u32,
    format: vk::Format,
    queue: vk::Queue,
    image_count: u32,
    ui: UiMeta,
) -> bool {
    let (panel_x, panel_y, rect_w, rect_h) = ui.rect;
    if rect_w < 2 || rect_h < 2 {
        return true;
    }
    if ui.width != extent_w as usize || ui.height != extent_h as usize {
        // Published frame is for a different window size; wait for the worker.
        return true;
    }
    let device = state.device;
    if device.is_null() || queue.is_null() {
        log("overlay: device or present queue is null");
        return false;
    }
    let t_start = std::time::Instant::now();
    let swap_rb = !is_bgra_format(format);
    let family = match family_for_queue(queue) {
        Some(family) => family,
        None => state.queue_family,
    };
    let depth = ((image_count as usize) + 2).clamp(4, 8);
    if !ensure_pipeline(state, f, queue, family, rect_w, rect_h, depth) {
        return false;
    }
    let pipeline = match state.pipe.as_mut() {
        Some(pipeline) => pipeline,
        None => return false,
    };
    let d = pipeline.depth;
    let frames = pipeline.frames;
    let slot_index = (frames % d as u64) as usize;
    let cmd = pipeline.slots[slot_index].cmd_out;
    let fence_in = pipeline.slots[slot_index].fence_in;
    let fence_out = pipeline.slots[slot_index].fence_out;

    // Reuse fences: both are depth frames old and already signalled.
    {
        if (f.wait_for_fences)(device, 1, &fence_in, 1, u64::MAX) != VK_SUCCESS {
            log("overlay: vkWaitForFences(copy-in reuse) failed");
            return false;
        }
        if (f.wait_for_fences)(device, 1, &fence_out, 1, u64::MAX) != VK_SUCCESS {
            log("overlay: vkWaitForFences(copy-out reuse) failed");
            return false;
        }
        if (f.reset_fences)(device, 1, &fence_out) != VK_SUCCESS {
            log("overlay: vkResetFences(copy-out) failed");
            return false;
        }
    }

    let mut upload_us: u64 = 0;
    {
        let staging = match pipeline.slots[slot_index].staging.as_ref() {
            Some(staging) => staging,
            None => return false,
        };
        let needed = rect_w as u64 * rect_h as u64 * 4u64;
        if staging.size < needed || staging.mapped == 0 {
            log("overlay: staging buffer too small for the menu panel");
            return false;
        }
        let staging_ptr = staging.mapped;
        let staging_buf = staging.buffer;
        let uploaded_generation = pipeline.slots[slot_index].uploaded_generation;
        let uploaded_rgba = pipeline.slots[slot_index].uploaded_rgba;
        let need_upload = uploaded_generation != ui.generation || uploaded_rgba != swap_rb;
        if need_upload {
            let t_upload = std::time::Instant::now();
            let panel_bytes = (rect_w as usize) * (rect_h as usize) * 4;
            let extracted = with_published(ui.generation, |published| {
                let dst = std::slice::from_raw_parts_mut(staging_ptr as *mut u8, panel_bytes);
                extract_panel(&published.pixels, published.width, ui.rect, dst, swap_rb)
            });
            match extracted {
                Some(true) => {
                    pipeline.slots[slot_index].uploaded_generation = ui.generation;
                    pipeline.slots[slot_index].uploaded_rgba = swap_rb;
                    upload_us = t_upload.elapsed().as_micros() as u64;
                }
                _ => {
                    // Newer generation replaced it mid-frame; retry next present.
                    return true;
                }
            }
        }

        if (f.reset_command_buffer)(cmd, vk::CommandBufferResetFlags::empty()) != VK_SUCCESS {
            log("overlay: vkResetCommandBuffer failed (opaque)");
            return false;
        }
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        if (f.begin_command_buffer)(cmd, &begin as *const _ as *const c_void) != VK_SUCCESS {
            log("overlay: vkBeginCommandBuffer failed (opaque)");
            return false;
        }
        image_barrier(
            f,
            cmd,
            image,
            vk::ImageLayout::PRESENT_SRC_KHR,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::PipelineStageFlags::ALL_COMMANDS,
            vk::AccessFlags::MEMORY_WRITE,
            vk::PipelineStageFlags::TRANSFER,
            vk::AccessFlags::TRANSFER_WRITE,
        );
        let region = make_copy_region(panel_x, panel_y, rect_w, rect_h);
        (f.cmd_copy_buffer_to_image)(
            cmd,
            staging_buf,
            image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            1,
            &region as *const _ as *const c_void,
        );
        image_barrier(
            f,
            cmd,
            image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::PRESENT_SRC_KHR,
            vk::PipelineStageFlags::TRANSFER,
            vk::AccessFlags::TRANSFER_WRITE,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::AccessFlags::empty(),
        );
        if (f.end_command_buffer)(cmd) != VK_SUCCESS {
            log("overlay: vkEndCommandBuffer failed (opaque)");
            return false;
        }
        let t_submit = std::time::Instant::now();
        {
            let cmds = [cmd];
            let submit = vk::SubmitInfo::default().command_buffers(&cmds);
            if (f.queue_submit)(queue, 1, &submit as *const _ as *const c_void, fence_out) != VK_SUCCESS {
                log("overlay: vkQueueSubmit failed (opaque)");
                return false;
            }
        }
        pipeline.started = true;
        pipeline.frames = frames + 1;
        let t_end = std::time::Instant::now();
        log_frame_timings(
            false,
            upload_us,
            0,
            0,
            t_end.duration_since(t_submit).as_micros() as u64,
            t_end.duration_since(t_start).as_micros() as u64,
        );
    }
    true
}

// ---------------------------------------------------------------- alpha path

/// Legacy path (KYTY_VICE250_ALPHA=1, or automatic fallback when a render does not
/// cover the panel rect with alpha = 255): read the panel rect back, blend the
/// menu on the CPU, copy it back.
unsafe fn draw_overlay_alpha(
    state: &mut DeviceState,
    f: &DeviceFns,
    image: vk::Image,
    extent_w: u32,
    extent_h: u32,
    format: vk::Format,
    queue: vk::Queue,
    image_count: u32,
    ui: UiMeta,
) -> bool {
    let (panel_x, panel_y, rect_w, rect_h) = ui.rect;
    if rect_w < 2 || rect_h < 2 {
        return true;
    }
    if ui.width != extent_w as usize || ui.height != extent_h as usize {
        return true;
    }
    let device = state.device;
    if device.is_null() || queue.is_null() {
        log("overlay: device or present queue is null");
        return false;
    }
    let t_start = std::time::Instant::now();
    let swap_rb = !is_bgra_format(format);
    let family = match family_for_queue(queue) {
        Some(family) => family,
        None => state.queue_family,
    };
    let depth = ((image_count as usize) + 2).clamp(4, 8);
    if !ensure_pipeline(state, f, queue, family, rect_w, rect_h, depth) {
        return false;
    }
    let pipeline = match state.pipe.as_mut() {
        Some(pipeline) => pipeline,
        None => return false,
    };
    let d = pipeline.depth;
    let frames = pipeline.frames;
    let write_index = (frames % d as u64) as usize;
    let blend_index = ((frames + 1) % d as u64) as usize;

    // ---- pass 1: copy this frame's panel background into ring[write] ----
    let (cmd_in, fence_in, write_buf) = {
        let slot = &pipeline.slots[write_index];
        let staging = match slot.staging.as_ref() {
            Some(staging) => staging,
            None => return false,
        };
        (slot.cmd_in, slot.fence_in, staging.buffer)
    };
    if (f.wait_for_fences)(device, 1, &fence_in, 1, u64::MAX) != VK_SUCCESS {
        log("overlay: vkWaitForFences(copy-in reuse) failed");
        return false;
    }
    if (f.reset_fences)(device, 1, &fence_in) != VK_SUCCESS {
        log("overlay: vkResetFences(copy-in) failed");
        return false;
    }
    if (f.reset_command_buffer)(cmd_in, vk::CommandBufferResetFlags::empty()) != VK_SUCCESS {
        log("overlay: vkResetCommandBuffer failed (alpha pass 1)");
        return false;
    }
    let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    if (f.begin_command_buffer)(cmd_in, &begin as *const _ as *const c_void) != VK_SUCCESS {
        log("overlay: vkBeginCommandBuffer failed (alpha pass 1)");
        return false;
    }
    image_barrier(
        f,
        cmd_in,
        image,
        vk::ImageLayout::PRESENT_SRC_KHR,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::PipelineStageFlags::ALL_COMMANDS,
        vk::AccessFlags::MEMORY_WRITE,
        vk::PipelineStageFlags::TRANSFER,
        vk::AccessFlags::TRANSFER_READ,
    );
    let region = make_copy_region(panel_x, panel_y, rect_w, rect_h);
    (f.cmd_copy_image_to_buffer)(
        cmd_in,
        image,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        write_buf,
        1,
        &region as *const _ as *const c_void,
    );
    if (f.end_command_buffer)(cmd_in) != VK_SUCCESS {
        log("overlay: vkEndCommandBuffer failed (alpha pass 1)");
        return false;
    }
    {
        let cmds = [cmd_in];
        let submit = vk::SubmitInfo::default().command_buffers(&cmds);
        if (f.queue_submit)(queue, 1, &submit as *const _ as *const c_void, fence_in) != VK_SUCCESS {
            log("overlay: vkQueueSubmit failed (alpha pass 1)");
            return false;
        }
    }
    pipeline.started = true;
    let t_after_in = std::time::Instant::now();

    // Warm-up: enough ring depth must be filled before the first blend.
    if frames + 1 < d as u64 {
        pipeline.frames = frames + 1;
        log_frame_timings(
            true,
            0,
            t_after_in.duration_since(t_start).as_micros() as u64,
            0,
            0,
            t_after_in.duration_since(t_start).as_micros() as u64,
        );
        return true;
    }

    // ---- pass 2: blend the cached menu over the previous background ----
    {
        let fence_prev_in = pipeline.slots[blend_index].fence_in;
        let fence_prev_out = pipeline.slots[blend_index].fence_out;
        if (f.wait_for_fences)(device, 1, &fence_prev_in, 1, u64::MAX) != VK_SUCCESS {
            log("overlay: vkWaitForFences(alpha copy-in) failed");
            return false;
        }
        if (f.wait_for_fences)(device, 1, &fence_prev_out, 1, u64::MAX) != VK_SUCCESS {
            log("overlay: vkWaitForFences(alpha copy-out) failed");
            return false;
        }
        if (f.reset_fences)(device, 1, &fence_prev_out) != VK_SUCCESS {
            log("overlay: vkResetFences(alpha copy-out) failed");
            return false;
        }
    }
    let t_after_wait = std::time::Instant::now();
    let (cmd_out, fence_out, blend_ptr, blend_buf) = {
        let slot = &pipeline.slots[blend_index];
        let staging = match slot.staging.as_ref() {
            Some(staging) => staging,
            None => return false,
        };
        if staging.mapped == 0 {
            log("overlay: staging buffer is not mapped");
            return false;
        }
        (slot.cmd_out, slot.fence_out, staging.mapped, staging.buffer)
    };
    let panel_bytes = (rect_w as usize) * (rect_h as usize) * 4;
    let blended = with_published(ui.generation, |published| {
        let dst = std::slice::from_raw_parts_mut(blend_ptr as *mut u8, panel_bytes);
        blend_panel(dst, rect_w, rect_h, &published.pixels, published.width, ui.rect, swap_rb);
    })
    .is_some();
    if !blended {
        log("overlay: UI generation changed mid-frame; copying background back unchanged");
    }
    let t_after_blend = std::time::Instant::now();

    if (f.reset_command_buffer)(cmd_out, vk::CommandBufferResetFlags::empty()) != VK_SUCCESS {
        log("overlay: vkResetCommandBuffer failed (alpha pass 2)");
        return false;
    }
    let begin = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    if (f.begin_command_buffer)(cmd_out, &begin as *const _ as *const c_void) != VK_SUCCESS {
        log("overlay: vkBeginCommandBuffer failed (alpha pass 2)");
        return false;
    }
    image_barrier(
        f,
        cmd_out,
        image,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::PipelineStageFlags::TRANSFER,
        vk::AccessFlags::TRANSFER_READ,
        vk::PipelineStageFlags::TRANSFER,
        vk::AccessFlags::TRANSFER_WRITE,
    );
    (f.cmd_copy_buffer_to_image)(
        cmd_out,
        blend_buf,
        image,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        1,
        &region as *const _ as *const c_void,
    );
    image_barrier(
        f,
        cmd_out,
        image,
        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        vk::ImageLayout::PRESENT_SRC_KHR,
        vk::PipelineStageFlags::TRANSFER,
        vk::AccessFlags::TRANSFER_WRITE,
        vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        vk::AccessFlags::empty(),
    );
    if (f.end_command_buffer)(cmd_out) != VK_SUCCESS {
        log("overlay: vkEndCommandBuffer failed (alpha pass 2)");
        return false;
    }
    {
        let cmds = [cmd_out];
        let submit = vk::SubmitInfo::default().command_buffers(&cmds);
        if (f.queue_submit)(queue, 1, &submit as *const _ as *const c_void, fence_out) != VK_SUCCESS {
            log("overlay: vkQueueSubmit failed (alpha pass 2)");
            return false;
        }
    }
    pipeline.frames = frames + 1;
    let t_end = std::time::Instant::now();
    log_frame_timings(
        true,
        0,
        t_after_in.duration_since(t_start).as_micros() as u64,
        t_after_wait.duration_since(t_after_in).as_micros() as u64
            + t_after_blend.duration_since(t_after_wait).as_micros() as u64,
        t_end.duration_since(t_after_blend).as_micros() as u64,
        t_end.duration_since(t_start).as_micros() as u64,
    );
    true
}

// ------------------------------------------------------------------ dispatch

unsafe fn draw_overlay(
    state: &mut DeviceState,
    f: &DeviceFns,
    image: vk::Image,
    extent_w: u32,
    extent_h: u32,
    format: vk::Format,
    queue: vk::Queue,
    image_count: u32,
    ui: UiMeta,
) -> bool {
    let alpha_forced = settings().alpha_mode;
    let use_alpha = alpha_forced || !ui.opaque;
    let mode = if use_alpha { 2u8 } else { 1u8 };
    if state.last_mode != mode {
        logf!(
            "overlay: presentation mode {} (alpha_forced={}, published_ui_opaque={})",
            if use_alpha { "ALPHA" } else { "OPAQUE" },
            alpha_forced,
            ui.opaque
        );
        state.last_mode = mode;
    }
    if use_alpha {
        draw_overlay_alpha(
            state, f, image, extent_w, extent_h, format, queue, image_count, ui,
        )
    } else {
        draw_overlay_opaque(
            state, f, image, extent_w, extent_h, format, queue, image_count, ui,
        )
    }
}
