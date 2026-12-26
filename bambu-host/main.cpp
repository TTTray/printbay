// SPDX-License-Identifier: AGPL-3.0-or-later
// Runs Bambu Lab's own network plugin, the one Bambu Studio and OrcaSlicer load, in a process of
// its own. Speaks JSON lines: requests on stdin, replies and events on stdout.
//
// Structure layouts and signatures are those of plugin series 02.08.04. They are passed by value,
// so another series would corrupt memory: any other version is refused at startup.
// Call order follows OrcaSlicer 2.5.4; the idea of a separate host comes from
// github.com/leolobato/bambu-gateway (MIT).
#include <dlfcn.h>
#include <unistd.h>

#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <iostream>
#include <map>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "json.hpp"
#include "params.h"
#include "cam.h"
using json = nlohmann::json;
using std::string;


static std::mutex out_mx;
static FILE* out;
static void emit(const json& j) {
  std::lock_guard<std::mutex> g(out_mx);
  string s = j.dump(-1, ' ', false, json::error_handler_t::replace);
  fwrite(s.data(), 1, s.size(), out);
  fputc('\n', out);
  fflush(out);
}
static void event(const char* k, json j) { j["event"] = k; emit(j); }

static void* lib;
static void* agent;
template <class F> static F sym(const char* n) {
  void* p = dlsym(lib, n);
  if (!p) throw std::runtime_error(string("The plugin has no ") + n);
  return reinterpret_cast<F>(p);
}
#define FN(ret, name, ...) sym<ret (*)(__VA_ARGS__)>("bambu_network_" name)

static void start(const json& a) {
  lib = dlopen(a.at("lib").get<string>().c_str(), RTLD_LAZY);
  if (!lib) throw std::runtime_error(string("Could not load the plugin: ") + dlerror());
  string v = FN(string, "get_version")();
  if (v.rfind("02.08.04", 0) != 0) throw std::runtime_error("Plugin version " + v + " is not supported");
  string dir = a.at("dir");
  agent = FN(void*, "create_agent", string)(dir);
  if (!agent) throw std::runtime_error("The plugin did not start");
  FN(int, "set_config_dir", void*, string)(agent, dir);
  FN(int, "init_log", void*)(agent);
  FN(int, "set_cert_file", void*, string, string)(agent, a.at("cert_dir"), a.at("cert_file"));
  std::map<string, string> h = a.at("headers").get<std::map<string, string>>();
  FN(int, "set_extra_http_header", void*, std::map<string, string>)(agent, h);
  using Msg = std::function<void(string, string)>;
  using Str = std::function<void(string)>;
  FN(int, "set_on_message_fn", void*, Msg)(agent, [](string d, string m) { event("message", {{"dev", d}, {"text", m}}); });
  FN(int, "set_on_printer_connected_fn", void*, Str)(agent, [](string d) { event("printer", {{"dev", d}}); });
  FN(int, "set_on_server_connected_fn", void*, std::function<void(int, int)>)(agent, [](int rc, int why) { event("server", {{"rc", rc}, {"why", why}}); });
  FN(int, "set_on_subscribe_failure_fn", void*, Str)(agent, [](string d) { event("subscribe_failed", {{"dev", d}}); });
  FN(int, "set_on_http_error_fn", void*, std::function<void(unsigned, string)>)(agent, [](unsigned c, string) { event("http_error", {{"code", c}}); });
  FN(int, "set_on_user_login_fn", void*, std::function<void(int, bool)>)(agent, [](int, bool in) { event("login", {{"in", in}}); });
  string cc = a.value("country", "US");
  FN(int, "set_get_country_code_fn", void*, std::function<string()>)(agent, [cc] { return cc; });
  FN(int, "set_country_code", void*, string)(agent, cc);
  FN(int, "track_enable", void*, bool)(agent, false);  // no usage tracking
  int rc = FN(int, "start", void*)(agent);
  if (rc != 0) throw std::runtime_error("The plugin did not start (" + std::to_string(rc) + ")");
}

static std::atomic<bool> printing{false};
static json call(const string& m, const json& a) {
  unsigned code = 0;
  string body;
  if (m == "start") { start(a); return {{"version", FN(string, "get_version")()}}; }
  if (!agent) throw std::runtime_error("Not started");
  if (m == "logged_in") return {{"in", FN(bool, "is_user_login", void*)(agent)}};
  if (m == "token") { int rc = FN(int, "get_my_token", void*, string, unsigned*, string*)(agent, a.at("ticket"), &code, &body); return {{"rc", rc}, {"http", code}, {"body", body}}; }
  if (m == "profile") { int rc = FN(int, "get_my_profile", void*, string, unsigned*, string*)(agent, a.at("token"), &code, &body); return {{"rc", rc}, {"http", code}, {"body", body}}; }
  if (m == "login") return {{"rc", FN(int, "change_user", void*, string)(agent, a.at("user"))}, {"in", FN(bool, "is_user_login", void*)(agent)}};
  if (m == "logout") return {{"rc", FN(int, "user_logout", void*, bool)(agent, true)}};
  if (m == "who") return {{"name", FN(string, "get_user_nickanme", void*)(agent)}};
  if (m == "devices") { int rc = FN(int, "get_user_print_info", void*, unsigned*, string*)(agent, &code, &body); return {{"rc", rc}, {"http", code}, {"body", body}}; }
  if (m == "connect") return {{"rc", FN(int, "connect_server", void*)(agent)}};
  if (m == "camera") {
    string who = a.at("dev"), ask = who + "|" + a.value("version", "") + "|\"tutk\"";
    FN(int, "get_camera_url", void*, string, std::function<void(string)>)(agent, ask, [who](string u) { event("camera", {{"dev", who}, {"url", u}}); });
    return json::object();
  }
  if (m == "connected") return {{"yes", FN(bool, "is_server_connected", void*)(agent)}};
  if (m == "subscribe") {
    int x = FN(int, "start_subscribe", void*, string)(agent, "app");
    int y = FN(int, "add_subscribe", void*, std::vector<string>)(agent, a.at("devs").get<std::vector<string>>());
    return {{"rc", x ? x : y}};
  }
  if (m == "select") return {{"rc", FN(int, "set_user_selected_machine", void*, string)(agent, a.at("dev"))}};
  if (m == "cert") { FN(void, "install_device_cert", void*, string, bool)(agent, a.at("dev"), false); return json::object(); }
  if (m == "send") return {{"rc", FN(int, "send_message", void*, string, string, int, int)(agent, a.at("dev"), a.at("text"), a.value("qos", 1), 0)}};
  if (m == "print") {
    if (printing.exchange(true)) throw std::runtime_error("Another print is being sent");
    PrintParams p;
    p.dev_id = a.at("dev");
    p.project_name = a.at("name");
    p.task_name = p.project_name;
    p.filename = p.config_filename = a.at("file");
    p.plate_index = a.at("plate");
    p.ams_mapping = a.value("ams_mapping", "");
    p.ams_mapping2 = a.value("ams_mapping2", "");
    p.task_use_ams = a.value("use_ams", false);
    p.connection_type = "cloud";
    p.print_type = "from_normal";
    p.task_bed_leveling = a.value("level", true);
    p.auto_bed_leveling = p.task_bed_leveling ? 1 : 0;
    p.task_flow_cali = a.value("flow", true);
    p.auto_flow_cali = p.task_flow_cali ? 2 : 0;
    p.task_record_timelapse = a.value("timelapse", false);
    p.task_bed_type = "auto";
    std::thread([p] {
      int rc = -99;
      try {
        rc = FN(int, "start_print", void*, PrintParams, std::function<void(int, int, string)>, std::function<bool()>, std::function<bool(int, string)>)(
            agent, p, [](int st, int c, string t) { event("print", {{"stage", st}, {"code", c}, {"text", t}}); }, [] { return false; }, [](int, string) { return true; });
      } catch (...) {}
      printing = false;
      event("print_done", {{"rc", rc}, {"dev", p.dev_id}});
    }).detach();
    return json::object();
  }
  throw std::runtime_error("Unknown request");
}

int main(int argc, char** argv) {
  if (argc == 3 && string(argv[1]) == "cam") _exit(cam::run(argv[2]));
  // The plugin prints to stdout; keep the real one for our own lines.
  out = fdopen(dup(1), "w");
  dup2(2, 1);
  string line;
  while (std::getline(std::cin, line)) {
    json r;
    try {
      json q = json::parse(line);
      r["id"] = q["id"];
      try { r["ok"] = call(q.at("m"), q.value("a", json::object())); } catch (const std::exception& e) { r["error"] = e.what(); }
    } catch (...) { continue; }
    emit(r);
  }
  _exit(0);  // the plugin's own threads do not stop politely
}
