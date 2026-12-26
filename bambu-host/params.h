// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) the OrcaSlicer and Bambu Studio authors
// Layout of plugin series 02.08.04 (OrcaSlicer 2.5.4, bambu_networking.hpp). Order matters.
#pragma once
#include <string>
using std::string;
struct PrintParams {
  string dev_id, task_name, project_name, preset_name, filename, config_filename;
  int plate_index = 1;
  string ftp_folder, ftp_file, ftp_file_md5, nozzle_mapping, ams_mapping, ams_mapping2, ams_mapping_info, nozzles_info, connection_type, comments;
  int origin_profile_id = 0, stl_design_id = 0;
  string origin_model_id, print_type, dst_file, dev_name;
  string dev_ip;
  bool use_ssl_for_ftp = true, use_ssl_for_mqtt = true;
  string username, password;
  bool task_bed_leveling = true, task_flow_cali = true, task_vibration_cali = false, task_layer_inspect = false, task_record_timelapse = false,
       task_timelapse_use_internal = false, task_use_ams = false;
  string task_bed_type, extra_options;
  int auto_bed_leveling = 0, auto_flow_cali = 0, auto_offset_cali = 0, extruder_cali_manual_mode = -1;
  bool task_ext_change_assist = false, try_emmc_print = false;
  string svc_context, slicer_uid, queue_plate_id;
};
