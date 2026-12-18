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
#include <string.h>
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

static void write_all(int fd, const char *buf, size_t n) {
  size_t off = 0;
  while (off < n) {
    ssize_t w = write(fd, buf + off, n - off);
    if (w < 0) {
      if (errno == EINTR) continue;
      break;
    }
    off += (size_t)w;
  }
}

int main(int argc, char **argv) {
  if (argc < 2) {
    fprintf(stderr, "usage: rss_runner <cmd> [args...]\n");
    return 2;
  }
  int pfd[2];
  if (pipe(pfd) < 0) {
    perror("pipe");
    return 1;
  }
  double t0 = now_ms();
  pid_t pid = fork();
  if (pid < 0) {
    perror("fork");
    close(pfd[0]);
    close(pfd[1]);
    return 1;
  }
  if (pid == 0) {
    close(pfd[0]);
    if (dup2(pfd[1], STDOUT_FILENO) < 0) {
      perror("dup2");
      _exit(127);
    }
    close(pfd[1]);
    execvp(argv[1], &argv[1]);
    perror("execvp");
    _exit(127);
  }
  close(pfd[1]);

  /* Forward child stdout while timestamping BENCH_START / BENCH_END markers. */
  char buf[4096];
  char line[256];
  size_t line_len = 0;
  int line_overflow = 0;
  int has_t0 = 0;
  int has_t1 = 0;
  double mark_t0 = 0.0;
  double mark_t1 = 0.0;
  for (;;) {
    ssize_t n = read(pfd[0], buf, sizeof(buf));
    if (n < 0) {
      if (errno == EINTR) continue;
      break;
    }
    if (n == 0) break;
    double read_t = now_ms();
    write_all(STDOUT_FILENO, buf, (size_t)n);
    for (ssize_t i = 0; i < n; i++) {
      char ch = buf[i];
      if (ch == '\n') {
        if (!line_overflow) {
          if (line_len == 11 && memcmp(line, "BENCH_START", 11) == 0) {
            mark_t0 = read_t;
            has_t0 = 1;
          } else if (line_len == 9 && memcmp(line, "BENCH_END", 9) == 0) {
            mark_t1 = read_t;
            has_t1 = 1;
          }
        }
        line_len = 0;
        line_overflow = 0;
      } else if (ch != '\r') {
        if (line_len < sizeof(line)) {
          line[line_len++] = ch;
        } else {
          line_overflow = 1;
        }
      }
    }
  }
  close(pfd[0]);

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
  if (has_t0 && has_t1 && mark_t1 >= mark_t0) {
    fprintf(stderr, "RUNNER wall_ms=%.3f mark_ms=%.3f rss_kb=%ld\n", t1 - t0, mark_t1 - mark_t0, rss_kb);
  } else {
    fprintf(stderr, "RUNNER wall_ms=%.3f rss_kb=%ld\n", t1 - t0, rss_kb);
  }
  if (WIFEXITED(status)) return WEXITSTATUS(status);
  if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
  return 1;
}
