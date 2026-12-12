/* Minimal POSIX/BSD child runner that measures wall-clock time and peak RSS
 * via wait4() + clock_gettime(CLOCK_MONOTONIC). Works on both Linux and macOS
 * without depending on /usr/bin/time.
 */
#define _DARWIN_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#define _DEFAULT_SOURCE
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static double now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

int main(int argc, char **argv) {
  if (argc < 2) {
    fprintf(stderr, "usage: rss_runner <cmd> [args...]\n");
    return 2;
  }
  double t0 = now_ms();
  pid_t pid = fork();
  if (pid < 0) {
    perror("fork");
    return 1;
  }
  if (pid == 0) {
    execvp(argv[1], &argv[1]);
    perror("execvp");
    _exit(127);
  }
  int status = 0;
  struct rusage ru;
  while (wait4(pid, &status, 0, &ru) < 0) {
    if (errno == EINTR) continue;
    perror("wait4");
    return 1;
  }
  double t1 = now_ms();
  long rss_kb = (long)ru.ru_maxrss;
#ifdef __APPLE__
  /* On macOS ru_maxrss is in bytes; convert to KiB. */
  rss_kb = (rss_kb + 1023) / 1024;
#endif
  fprintf(stderr, "RUNNER wall_ms=%.3f rss_kb=%ld\n", t1 - t0, rss_kb);
  if (WIFEXITED(status)) return WEXITSTATUS(status);
  if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
  return 1;
}
