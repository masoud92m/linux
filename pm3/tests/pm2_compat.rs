use pm3::backup::{load_pm2_dump, LogRotateSettings};
use pm3::config::{load_ecosystem_file, parse_dotenv};
use pm3::cron_watch::CronSchedule;
use pm3::logrotate::rotate_logs_if_needed;
use pm3::model::{parse_byte_size, parse_duration_ms, ExecMode};
use pm3::paths::PmPaths;
use pm3::tui::tail_last_lines;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn temp_test_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("pm3_test_{tag}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn parses_real_world_pm2_dump_and_falls_back_to_bak() {
    let home = temp_test_dir("dump_compat");
    let paths = PmPaths::from_home(home.clone());
    paths.ensure_dirs().unwrap();

    let real_pm2_dump = r#"[
      {
        "PATH": "/usr/local/bin:/usr/bin:/bin",
        "PM2_HOME": "/tmp/mock_pm2",
        "NODE_APP_INSTANCE": 0,
        "_tree_pids": [1227],
        "args": ["-c", "./frpc -c frpc.toml"],
        "automation": true,
        "autorestart": true,
        "autostart": true,
        "axm_actions": [],
        "axm_dynamic": {},
        "axm_monitor": {},
        "axm_options": {},
        "created_at": 1791008205407,
        "env": {
          "CUSTOM_TOKEN": "abc123",
          "PORT": "8080"
        },
        "exec_interpreter": "none",
        "exec_mode": "fork_mode",
        "exit_code": 0,
        "filter_env": [],
        "instance_var": "NODE_APP_INSTANCE",
        "kill_retry_time": 100,
        "km_link": false,
        "merge_logs": true,
        "name": "frpc",
        "namespace": "default",
        "node_args": [],
        "pm_cwd": "/tmp",
        "pm_err_log_path": "/tmp/mock_pm2/logs/frpc-error.log",
        "pm_exec_path": "/usr/bin/bash",
        "pm_out_log_path": "/tmp/mock_pm2/logs/frpc-out.log",
        "pm_pid_path": "/tmp/mock_pm2/pids/frpc-1.pid",
        "pm_uptime": 1792819143111,
        "pmx": true,
        "restart_delay": 1000,
        "restart_time": 7,
        "status": "online",
        "treekill": true,
        "unique_id": "0e2289ea-58c5-4f9a-84c7-2068b960552d",
        "unstable_restarts": 0,
        "username": "masoud",
        "version": "N/A",
        "vizion": true,
        "vizion_running": false,
        "watch": false,
        "windowsHide": true
      }
    ]"#;

    fs::write(&paths.dump_file, real_pm2_dump).unwrap();
    let (apps, used) = load_pm2_dump(&paths, None).unwrap();
    assert_eq!(used, paths.dump_file);
    assert_eq!(apps.len(), 1);
    let app = &apps[0];
    assert_eq!(app.name, "frpc");
    assert_eq!(app.script, "/usr/bin/bash");
    assert_eq!(app.interpreter, "none");
    assert_eq!(app.args, vec!["-c", "./frpc -c frpc.toml"]);
    assert_eq!(app.restart_delay_ms, 1000);
    assert_eq!(app.restored_restart_time, Some(7));
    assert_eq!(app.env.get("CUSTOM_TOKEN").map(String::as_str), Some("abc123"));
    assert!(app.extra_pm2_fields.contains_key("vizion"));

    // Corrupt primary dump.pm2 and verify automatic fallback to dump.pm2.bak!
    fs::copy(&paths.dump_file, &paths.dump_bak_file).unwrap();
    fs::write(&paths.dump_file, "{corrupt_json").unwrap();
    let (bak_apps, used_bak) = load_pm2_dump(&paths, None).unwrap();
    assert_eq!(used_bak, paths.dump_bak_file);
    assert_eq!(bak_apps.len(), 1);
    assert_eq!(bak_apps[0].name, "frpc");

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn parses_js_yaml_toml_and_dotenv_without_nodejs() {
    let dir = temp_test_dir("ecosystems");

    // 1. ecosystem.config.js (with comments, single quotes, trailing commas, __dirname, || fallback, deploy)
    let js_path = dir.join("ecosystem.config.js");
    fs::write(
        &js_path,
        r#"
        // PM2 JS config without needing Node installed!
        const path = require('path');
        module.exports = {
          apps: [
            {
              name: 'web-api',
              script: './server.js',
              cwd: __dirname,
              instances: 'max',
              exec_mode: 'cluster',
              max_memory_restart: '256M',
              min_uptime: '5s',
              env: {
                NODE_ENV: 'development',
                PORT: process.env.NONEXISTENT_PM3_PORT || 4500,
              },
              env_production: {
                NODE_ENV: 'production',
                PORT: 8080,
              },
            },
          ],
          deploy: {
            production: {
              user: 'ubuntu',
              host: ['10.0.0.1', '10.0.0.2'],
              ref: 'origin/main',
              repo: 'git@github.com:org/web-api.git',
              path: '/var/www/web-api',
              'post-deploy': 'pm3 reload ecosystem.config.js --env production',
            }
          }
        };
        "#,
    )
    .unwrap();

    let mut eco_js = load_ecosystem_file(&js_path).unwrap();
    assert_eq!(eco_js.apps.len(), 1);
    assert_eq!(eco_js.apps[0].name, "web-api");
    assert_eq!(eco_js.apps[0].instances, 0);
    assert_eq!(eco_js.apps[0].exec_mode, ExecMode::Cluster);
    assert_eq!(eco_js.apps[0].max_memory_restart, Some(256 * 1024 * 1024));
    assert_eq!(eco_js.apps[0].min_uptime_ms, 5000);
    assert_eq!(eco_js.apps[0].env.get("PORT").map(String::as_str), Some("4500"));
    eco_js.apps[0].apply_env_profile(Some("production"));
    assert_eq!(eco_js.apps[0].env.get("PORT").map(String::as_str), Some("8080"));
    assert_eq!(eco_js.deploy["production"].hosts.len(), 2);

    // 2. ecosystem.yml
    let yml_path = dir.join("ecosystem.yml");
    fs::write(
        &yml_path,
        r#"
apps:
  - name: worker
    script: ./worker.py
    instances: 2
    autorestart: true
    env:
      QUEUE: critical
"#,
    )
    .unwrap();
    let eco_yml = load_ecosystem_file(&yml_path).unwrap();
    assert_eq!(eco_yml.apps.len(), 1);
    assert_eq!(eco_yml.apps[0].name, "worker");
    assert_eq!(eco_yml.apps[0].instances, 2);
    assert_eq!(
        eco_yml.apps[0].env.get("QUEUE").map(String::as_str),
        Some("critical")
    );

    // 3. ecosystem.toml
    let toml_path = dir.join("ecosystem.toml");
    fs::write(
        &toml_path,
        r#"
[[apps]]
name = "rust-gateway"
script = "/usr/local/bin/gateway"
interpreter = "none"
max_memory_restart = "128M"

[apps.env]
RUST_LOG = "info"
"#,
    )
    .unwrap();
    let eco_toml = load_ecosystem_file(&toml_path).unwrap();
    assert_eq!(eco_toml.apps.len(), 1);
    assert_eq!(eco_toml.apps[0].name, "rust-gateway");
    assert_eq!(eco_toml.apps[0].max_memory_restart, Some(128 * 1024 * 1024));
    assert_eq!(
        eco_toml.apps[0].env.get("RUST_LOG").map(String::as_str),
        Some("info")
    );

    // 4. .env
    let env_map = parse_dotenv("export DB_HOST=\"127.0.0.1\"\nPORT=9090 # inline comment\n");
    assert_eq!(env_map.get("DB_HOST").map(String::as_str), Some("127.0.0.1"));
    assert_eq!(env_map.get("PORT").map(String::as_str), Some("9090"));

    assert_eq!(parse_byte_size("512K"), Some(512 * 1024));
    assert_eq!(parse_duration_ms("2m"), Some(120_000));
    assert!(CronSchedule::parse("*/5 * * * *").is_ok());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn native_gzip_logrotate_and_reverse_tail_work() {
    let dir = temp_test_dir("logrotate");
    let log_file = dir.join("heavy-out.log");
    let mut payload = String::new();
    for i in 1..=500 {
        payload.push_str(&format!("log line number {i}\n"));
    }
    fs::write(&log_file, payload.as_bytes()).unwrap();

    let last_3 = tail_last_lines(&log_file, 3);
    assert_eq!(
        last_3,
        vec![
            "log line number 498",
            "log line number 499",
            "log line number 500"
        ]
    );

    let settings = LogRotateSettings {
        enabled: true,
        max_size_bytes: 1024,
        retain: 2,
        compress: true,
        worker_interval_secs: 10,
    };
    rotate_logs_if_needed(&[log_file.clone()], &settings);

    // Live file truncated to 0 bytes in-place, and `.log.gz` archive created!
    assert_eq!(fs::metadata(&log_file).unwrap().len(), 0);
    let gz_count = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".log.gz"))
        .count();
    assert_eq!(gz_count, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn end_to_end_daemon_lifecycle_scale_save_resurrect_and_backup() {
    let home = temp_test_dir("e2e_daemon");
    let bin = env!("CARGO_BIN_EXE_pm3");

    let run_pm3 = |args: &[&str]| -> String {
        let out = Command::new(bin)
            .args(args)
            .env("PM3_HOME", &home)
            .output()
            .expect("failed running pm3 binary");
        assert!(
            out.status.success(),
            "pm3 {:?} failed:\nstdout: {}\nstderr: {}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    // 1. Start a lightweight background shell loop
    run_pm3(&[
        "start",
        "echo hello-pm3 && sleep 30",
        "--name",
        "demo-worker",
    ]);
    std::thread::sleep(Duration::from_millis(150));

    // 2. Verify PM2-compatible `jlist` JSON & captured stdout log
    let jlist_raw = run_pm3(&["jlist"]);
    let jlist: Value = serde_json::from_str(&jlist_raw).unwrap();
    let arr = jlist.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["name"], "demo-worker");
    assert_eq!(arr[0]["pm2_env"]["status"], "online");
    assert!(arr[0]["pid"].as_u64().unwrap() > 0);

    let log_out = run_pm3(&["logs", "demo-worker", "--nostream", "--raw"]);
    assert!(log_out.contains("hello-pm3"));

    // 3. Dynamically scale 1 -> 3 instances
    run_pm3(&["scale", "demo-worker", "3"]);
    let jlist_scaled: Value = serde_json::from_str(&run_pm3(&["jlist"])).unwrap();
    assert_eq!(jlist_scaled.as_array().unwrap().len(), 3);

    // 4. Save `dump.pm2`, create portable `.pm3bak.gz` backup, delete all, and resurrect!
    run_pm3(&["save"]);
    assert!(home.join("dump.pm2").is_file());
    let bak_archive = home.join("test-bundle.pm3bak.gz");
    run_pm3(&["backup", "create", bak_archive.to_str().unwrap()]);
    assert!(bak_archive.is_file());

    run_pm3(&["delete", "all"]);
    let empty_jlist: Value = serde_json::from_str(&run_pm3(&["jlist"])).unwrap();
    assert_eq!(empty_jlist.as_array().unwrap().len(), 0);

    run_pm3(&["resurrect"]);
    let resurrected: Value = serde_json::from_str(&run_pm3(&["jlist"])).unwrap();
    assert_eq!(resurrected.as_array().unwrap().len(), 3);

    // 5. Shut down daemon cleanly
    run_pm3(&["kill"]);
    assert!(!home.join("pm3.sock").exists());

    let _ = fs::remove_dir_all(&home);
}
