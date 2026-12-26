// SPDX-License-Identifier: AGPL-3.0-or-later
// Video through the Bambu account: "host cam <library>" reads one address on stdin and writes frames to stdout.
// Record: 4 bytes length, 1 byte flags (1 full picture, 2 size "w h"), 8 bytes time in 100 ns, data. Big endian.
#pragma once
#include <dlfcn.h>
#include <signal.h>
#include <unistd.h>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <iostream>
#include <string>
#include <thread>
namespace cam {
// The library's own C interface, as in OrcaSlicer's BambuTunnel.h.
struct Info { int type, sub_type, a, b, c, format_type, format_size, max_frame_size; const unsigned char* format; };
struct Sample { int track, size, flags; const unsigned char* data; unsigned long long time; };
enum { ok, ended, would_block, buffer_limit };
inline bool put(FILE* f, int flags, uint64_t t, const void* p, uint32_t n) {
  unsigned char h[13];
  for (int i = 0; i < 4; i++) h[i] = n >> (24 - 8 * i);
  h[4] = flags;
  for (int i = 0; i < 8; i++) h[5 + i] = t >> (56 - 8 * i);
  return fwrite(h, 1, 13, f) == 13 && fwrite(p, 1, n, f) == n && fflush(f) == 0;
}
static std::atomic<bool> stop{false};
inline int run(const char* path) {
  signal(SIGPIPE, SIG_IGN);
  FILE* out = fdopen(dup(1), "w");
  dup2(2, 1);  // the library prints to stdout
  std::string url;
  std::getline(std::cin, url);
  // Whoever started us closes our input when done. A killed connection keeps one of the printer's few places taken.
  std::thread([] { char c; while (read(0, &c, 1) > 0) {} stop = true; }).detach();
  void* lib = dlopen(path, RTLD_LAZY);
  if (!lib) return 3;
#define CAM(ret, name, ...) auto name = reinterpret_cast<ret (*)(__VA_ARGS__)>(dlsym(lib, "Bambu_" #name)); if (!name) return 3
  CAM(int, Init); CAM(int, Create, void**, const char*); CAM(void, SetLogger, void*, void (*)(void*, int, const char*), void*); CAM(int, Open, void*);
  CAM(int, StartStream, void*, bool); CAM(int, GetStreamCount, void*); CAM(int, GetStreamInfo, void*, int, Info*); CAM(int, ReadSample, void*, Sample*); CAM(void, Close, void*); CAM(void, Destroy, void*);
#undef CAM
  static void (*free_msg)(const char*) = reinterpret_cast<void (*)(const char*)>(dlsym(lib, "Bambu_FreeLogMsg"));
  auto began = std::chrono::steady_clock::now();
  auto secs = [&] { return std::chrono::duration<double>(std::chrono::steady_clock::now() - began).count(); };
  void* t = nullptr;
  Init();
  if (Create(&t, url.c_str())) return 4;
  SetLogger(t, [](void*, int, const char* m) { if (free_msg) free_msg(m); }, nullptr);  // its log holds keys: drop it
  auto bye = [&](int code) { Close(t); Destroy(t); return code; };
  if (Open(t)) return bye(4);
  int r;
  while ((r = StartStream(t, true)) == would_block && secs() < 20 && !stop) usleep(50000);
  if (r) return bye(5);
  int track = -1;
  for (int i = 0, n = GetStreamCount(t); i < n; i++) {
    Info f{};
    if (GetStreamInfo(t, i, &f) == 0 && f.type == 0 && f.sub_type == 0) {
      track = i;
      std::string s = std::to_string(f.a) + " " + std::to_string(f.b);
      if (!put(out, 2, 0, s.data(), s.size())) return bye(0);
    }
  }
  if (track < 0) return bye(6);
  while (!stop) {
    Sample s{};
    r = ReadSample(t, &s);
    if (r == would_block || r == buffer_limit) { usleep(8000); continue; }
    if (r) return bye(7);
    if (s.track == track && s.size > 0 && !put(out, s.flags & 1, s.time, s.data, s.size)) break;
  }
  return bye(0);
}
}  // namespace cam
