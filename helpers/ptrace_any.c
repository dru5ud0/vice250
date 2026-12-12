// Allows the menu process to attach to the game.
//
// Kyty runs the game as an ordinary process; attaching to it needs ptrace. With
// Yama's default ptrace_scope=1 only a parent may attach, so this preload marks
// the game as ptraceable by anyone in the same session.
//
//   gcc -shared -fPIC -O2 -o libptrace_any.so ptrace_any.c
//   LD_PRELOAD=/path/to/libptrace_any.so your-kyty-launch.sh
#define _GNU_SOURCE
#include <sys/prctl.h>

__attribute__((constructor)) static void vice250_ptrace_any(void) {
    prctl(PR_SET_PTRACER, PR_SET_PTRACER_ANY, 0, 0, 0);
}