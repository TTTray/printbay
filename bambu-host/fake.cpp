// SPDX-License-Identifier: AGPL-3.0-or-later
// Test stand-in for Bambu's plugin: same entry points, one pretend P2S, no network.
#include <chrono>
#include <cstdlib>
#include <fstream>
#include <functional>
#include <map>
#include <mutex>
#include <thread>
#include <vector>
#include "json.hpp"
#include "params.h"
using json = nlohmann::json;
#define X extern "C" __attribute__((visibility("default")))
static std::function<void(string, string)> on_msg;
static std::function<void(string)> on_printer;
static bool logged, online, cert, asked, trusted;
static string dir, selected, state = "IDLE", file;
static int pct;
static std::mutex mx;
static const string DEV = "FAKEP2S00000001";
static void note(const string& s) { std::lock_guard<std::mutex> g(mx); std::ofstream(dir + "/calls.log", std::ios::app) << s << "\n"; }
static void later(int ms, std::function<void()> f) { std::thread([=] { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); f(); }).detach(); }
static void report() {
  json p = {{"command","push_status"},{"msg",0},{"gcode_state",state},{"mc_percent",pct},{"mc_remaining_time",(100-pct)/10},{"layer_num",pct},{"total_layer_num",100},{"subtask_name",file},{"nozzle_temper",25.0},{"nozzle_target_temper",0},{"bed_temper",24.0},{"bed_target_temper",0},{"fun","64039FD1B3FF9CB3"},{"print_error",0},{"lights_report",json::array({{{"node","chamber_light"},{"mode","on"}}})}};
  if (on_msg) on_msg("device/" + DEV, json{{"print", p}}.dump());
}
X string bambu_network_get_version() { return getenv("FAKE_VERSION") ? getenv("FAKE_VERSION") : "02.08.04.60"; }
X void* bambu_network_create_agent(string d) { dir = d; logged = std::ifstream(dir + "/user").good(); return &dir; }
X int bambu_network_set_config_dir(void*, string) { return 0; }
X int bambu_network_init_log(void*) { return 0; }
X int bambu_network_set_cert_file(void*, string, string) { return 0; }
X int bambu_network_set_extra_http_header(void*, std::map<string, string> h) { note("headers " + std::to_string(h.size())); return 0; }
X int bambu_network_set_on_message_fn(void*, std::function<void(string, string)> f) { on_msg = f; return 0; }
X int bambu_network_set_on_printer_connected_fn(void*, std::function<void(string)> f) { on_printer = f; return 0; }
X int bambu_network_set_on_server_connected_fn(void*, std::function<void(int, int)>) { return 0; }
X int bambu_network_set_on_subscribe_failure_fn(void*, std::function<void(string)>) { return 0; }
X int bambu_network_set_on_http_error_fn(void*, std::function<void(unsigned, string)>) { return 0; }
X int bambu_network_set_on_user_login_fn(void*, std::function<void(int, bool)>) { return 0; }
X int bambu_network_set_get_country_code_fn(void*, std::function<string()> f) { note("country " + f()); return 0; }
X int bambu_network_set_country_code(void*, string) { return 0; }
X int bambu_network_track_enable(void*, bool on) { note(on ? "track on" : "track off"); return 0; }
X int bambu_network_start(void*) { return 0; }
X bool bambu_network_is_user_login(void*) { return logged; }
X int bambu_network_get_my_token(void*, string t, unsigned* c, string* b) { bool k = t == "good"; *c = k ? 200 : 401; *b = k ? R"({"accessToken":"at","refreshToken":"rt","expiresIn":3600})" : "{}"; return k ? 0 : -1; }
X int bambu_network_get_my_profile(void*, string t, unsigned* c, string* b) { *c = 200; *b = R"({"uidStr":"77","name":"Fake User","account":"x"})"; return t == "at" ? 0 : -1; }
X int bambu_network_change_user(void*, string u) { json j = json::parse(u); logged = j["data"]["token"] == "at" && j["data"]["user"]["uid"] == "77"; std::ofstream(dir + "/user") << 1; return 0; }
X int bambu_network_user_logout(void*, bool) { logged = false; remove((dir + "/user").c_str()); return 0; }
X string bambu_network_get_user_nickanme(void*) { return "Fake User"; }
X int bambu_network_get_user_print_info(void*, unsigned* c, string* b) { *c = 200; *b = json{{"devices", json::array({{{"dev_id", DEV}, {"name", "Shop P2S"}, {"dev_product_name", "P2S"}, {"dev_online", true}, {"dev_access_code", "SECRET99"}}})}}.dump(); return 0; }
X int bambu_network_connect_server(void*) { later(200, [] { online = true; }); return 0; }
X bool bambu_network_is_server_connected(void*) { return online; }
X int bambu_network_start_subscribe(void*, string) { return 0; }
X int bambu_network_add_subscribe(void*, std::vector<string> d) { return !d.empty() && d[0] == DEV ? 0 : -1; }
X int bambu_network_set_user_selected_machine(void*, string d) { if (d.empty()) { selected = d; return 0; } if (d != DEV) return -2; selected = d; later(100, [] { if (on_printer) on_printer(DEV); }); return 0; }
X void bambu_network_install_device_cert(void*, string d, bool lan) { note("cert " + d + (lan ? " lan" : " cloud")); later(100, [] { cert = trusted = true; if (on_msg) on_msg(DEV, "device_cert_installed"); }); }
X int bambu_network_send_message(void*, string d, string t, int qos, int) {
  if (d != selected || !cert || !online) return -4;
  json j = json::parse(t);
  note("send q" + std::to_string(qos) + " " + t);
  if (j.contains("pushing")) asked = true;
  if (j.contains("info")) later(30, [] { if (on_msg) on_msg(DEV, R"({"info":{"command":"get_version","module":[{"name":"ota","sw_ver":"01.03.00.00"}]}})"); });
  string c = j.contains("print") ? j["print"].value("command", "") : "";
  // Like a P2S with Developer Mode off: it forgets certificates when it restarts, and refuses low numbers.
  if (remove((dir + "/reboot").c_str()) == 0) trusted = false;
  if (!c.empty()) {
    string id = j["print"].value("sequence_id", "0");
    bool good = trusted && std::stol(id) >= 2000 && !std::ifstream(dir + "/distrust").good();
    string r = json{{"print", {{"command", c}, {"sequence_id", id}, {"result", good ? "SUCCESS" : "failed"}, {"reason", good ? "SUCCESS" : "mqtt message verify failed"}}}}.dump();
    later(30, [r] { if (on_msg) on_msg(DEV, r); });
    if (!good) return 0;
  }
  if (c == "pause") state = "PAUSE"; else if (c == "resume") state = "RUNNING"; else if (c == "stop") state = "FAILED";
  later(50, report);
  return 0;
}
X int bambu_network_start_print(void*, PrintParams p, std::function<void(int, int, string)> up, std::function<bool()> stop, std::function<bool(int, string)> wait) {
  // Reads fields from all over the structure, so a layout slip shows up here.
  std::ifstream f(p.filename, std::ios::binary | std::ios::ate);
  note("print " + json{{"dev", p.dev_id}, {"name", p.task_name}, {"plate", p.plate_index}, {"bytes", (long)f.tellg()}, {"map", p.ams_mapping}, {"map2", p.ams_mapping2}, {"conn", p.connection_type}, {"type", p.print_type}, {"ams", p.task_use_ams}, {"level", p.auto_bed_leveling}, {"flow", p.auto_flow_cali}, {"manual", p.extruder_cali_manual_mode}, {"bed", p.task_bed_type}, {"tail", p.queue_plate_id}}.dump());
  up(1, 0, "uploading");
  if (stop() || !f) return -1;
  std::this_thread::sleep_for(std::chrono::milliseconds(300));
  file = p.task_name; state = "RUNNING"; pct = 5; report();
  return wait(0, "{}") ? 0 : -1;
}

// Video. Like the real one, it gives no address until the printer's status has been asked for.
X int bambu_network_get_camera_url(void*, string ask, std::function<void(string)> cb) {
  note("camera " + ask);
  if (!asked) { later(20, [] { if (on_msg) on_msg(DEV, "wait_info"); }); return 0; }
  later(50, [=] { cb(ask.rfind(DEV + "|01.03.00.00|", 0) == 0 ? "bambu:///tutk?uid=FAKEUID&authkey=k&passwd=p&region=us" : "refused [3]"); });
  return 0;
}
struct Info { int type, sub_type, a, b, c, format_type, format_size, max_frame_size; const unsigned char* format; };
struct Sample { int track, size, flags; const unsigned char* data; unsigned long long time; };
static std::vector<string> frames;
static size_t at;
static int waits = 3;
static std::chrono::steady_clock::time_point due;
X int Bambu_Init() { return 0; }
X int Bambu_Create(void** t, const char* u) {
  string s = u;
  if (s.find("uid=FAKEUID") == string::npos || s.find("&device=" + DEV) == string::npos) return -1;
  *t = &frames;
  std::ifstream f(getenv("FAKE_H264"), std::ios::binary);
  string b((std::istreambuf_iterator<char>(f)), {}), aud("\0\0\0\1\x09", 5);
  for (size_t i = 0; i != string::npos && i < b.size();) { size_t n = b.find(aud, i + 5); frames.push_back(b.substr(i, n == string::npos ? n : n - i)); i = n; }
  return frames.empty() ? -1 : 0;
}
X void Bambu_SetLogger(void*, void (*)(void*, int, const char*), void*) { puts("noise on stdout"); }
X void Bambu_FreeLogMsg(const char*) {}
static void tell(const char* s) { std::ofstream(getenv("FAKE_LOG"), std::ios::app) << s << "\n"; }
X int Bambu_Open(void*) { tell("open"); return 0; }
X void Bambu_Close(void*) { tell("close"); }
X void Bambu_Destroy(void*) {}
X int Bambu_StartStream(void*, bool) { return waits-- > 0 ? 2 : 0; }
X int Bambu_GetStreamCount(void*) { return 1; }
X int Bambu_GetStreamInfo(void*, int, Info* i) { *i = {0, 0, 320, 180, 30, 1, 0, 0, nullptr}; return 0; }
X int Bambu_ReadSample(void*, Sample* s) {
  auto now = std::chrono::steady_clock::now();
  if (now < due) return 2;
  due = now + std::chrono::milliseconds(33);
  const string& f = frames[at % frames.size()];
  bool key = f.find(string("\0\0\1\x65", 4)) != string::npos;
  *s = {0, (int)f.size(), key, (const unsigned char*)f.data(), at++ * 333333ull};
  return 0;
}
