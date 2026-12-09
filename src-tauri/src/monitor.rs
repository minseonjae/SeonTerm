use std::collections::HashMap;

use russh::client;
use russh::ChannelMsg;
use serde::Serialize;
use tauri::Emitter;
use tokio::task::JoinHandle;

use crate::ssh_client::CheckingHandler as MonitorSshHandler;
use crate::AppState;

#[derive(Clone, Serialize)]
pub struct MonitorData {
    pub session_id: String,
    pub cpu_percent: f64,
    pub mem_total_mb: u64,
    pub mem_used_mb: u64,
    pub mem_percent: f64,
    pub disk_total_gb: f64,
    pub disk_used_gb: f64,
    pub disk_percent: f64,
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    pub net_rx_speed: f64, // bytes/sec
    pub net_tx_speed: f64, // bytes/sec
    pub load_avg: String,
    pub uptime: String,
}

pub struct MonitorManager {
    pub tasks: HashMap<String, JoinHandle<()>>,
}

impl MonitorManager {
    pub fn new() -> Self {
        MonitorManager {
            tasks: HashMap::new(),
        }
    }
}

/// Execute a command over SSH and return the output
async fn exec_command(
    handle: &client::Handle<MonitorSshHandler>,
    cmd: &str,
) -> Result<String, anyhow::Error> {
    let mut channel = handle.channel_open_session().await?;
    channel.exec(true, cmd).await?;

    let mut output = String::new();
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) => {
                output.push_str(&String::from_utf8_lossy(&data));
            }
            Some(ChannelMsg::Eof) | None => break,
            _ => {}
        }
    }
    Ok(output)
}

/// Parse /proc/stat for CPU usage (returns user, nice, system, idle, iowait, irq, softirq, steal)
fn parse_cpu_stats(stat_output: &str) -> Option<Vec<u64>> {
    for line in stat_output.lines() {
        if line.starts_with("cpu ") {
            let parts: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .filter_map(|s| s.parse().ok())
                .collect();
            if parts.len() >= 4 {
                return Some(parts);
            }
        }
    }
    None
}

fn calc_cpu_percent(prev: &[u64], curr: &[u64]) -> f64 {
    let prev_idle = prev.get(3).unwrap_or(&0) + prev.get(4).unwrap_or(&0);
    let curr_idle = curr.get(3).unwrap_or(&0) + curr.get(4).unwrap_or(&0);
    let prev_total: u64 = prev.iter().sum();
    let curr_total: u64 = curr.iter().sum();

    let total_diff = curr_total.saturating_sub(prev_total) as f64;
    let idle_diff = curr_idle.saturating_sub(prev_idle) as f64;

    if total_diff == 0.0 {
        return 0.0;
    }
    ((total_diff - idle_diff) / total_diff * 100.0).min(100.0).max(0.0)
}

fn parse_meminfo(meminfo: &str) -> (u64, u64) {
    let mut total_kb = 0u64;
    let mut available_kb = 0u64;

    for line in meminfo.lines() {
        if line.starts_with("MemTotal:") {
            total_kb = line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        } else if line.starts_with("MemAvailable:") {
            available_kb = line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        }
    }
    let total_mb = total_kb / 1024;
    let used_mb = total_kb.saturating_sub(available_kb) / 1024;
    (total_mb, used_mb)
}

fn parse_df(df_output: &str) -> (f64, f64) {
    // Parse df -BG output: Filesystem 1G-blocks Used Available Use% Mounted
    for line in df_output.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 4 {
            let total = parts[1].trim_end_matches('G').parse::<f64>().unwrap_or(0.0);
            let used = parts[2].trim_end_matches('G').parse::<f64>().unwrap_or(0.0);
            return (total, used);
        }
    }
    (0.0, 0.0)
}

fn parse_net_dev(net_output: &str) -> (u64, u64) {
    let mut rx_total = 0u64;
    let mut tx_total = 0u64;

    for line in net_output.lines() {
        let line = line.trim();
        if line.starts_with("lo:") {
            continue;
        }
        if let Some(pos) = line.find(':') {
            let data = &line[pos + 1..];
            let parts: Vec<&str> = data.split_whitespace().collect();
            if parts.len() >= 9 {
                rx_total += parts[0].parse::<u64>().unwrap_or(0);
                tx_total += parts[8].parse::<u64>().unwrap_or(0);
            }
        }
    }
    (rx_total, tx_total)
}

fn parse_uptime(uptime_output: &str) -> (String, String) {
    // Parse /proc/uptime: "12345.67 98765.43"
    // Parse /proc/loadavg: "0.15 0.20 0.18 1/234 5678"
    let uptime = uptime_output
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|secs| {
            let days = secs as u64 / 86400;
            let hours = (secs as u64 % 86400) / 3600;
            let mins = (secs as u64 % 3600) / 60;
            if days > 0 {
                format!("{}d {}h {}m", days, hours, mins)
            } else if hours > 0 {
                format!("{}h {}m", hours, mins)
            } else {
                format!("{}m", mins)
            }
        })
        .unwrap_or_else(|| "N/A".to_string());

    (uptime, String::new())
}

#[tauri::command]
pub async fn start_monitor(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    session_id: String,
    opts: crate::ssh_client::ConnectOpts,
) -> Result<bool, String> {
    // 접속까지 모두 작업 안에서 하고, 작업은 접속을 기다리기 전에 바로 등록한다.
    // 그래야 접속하는 몇 초 사이에 탭이 닫혀도 stop_monitor가 이 작업을 찾아 멈출 수 있다.
    let mut manager = state.monitor_manager.lock().await;
    if manager.tasks.get(&session_id).is_some_and(|t| !t.is_finished()) {
        return Ok(true); // Already monitoring
    }

    let sid = session_id.clone();
    let app_handle = app.clone();

    let task = tokio::spawn(async move {
        // 모니터링 전용 SSH 연결 (SFTP와 같은 호환 접속 모듈).
        // known_hosts에 이미 있는 서버만 접속한다 (터미널 로그인 때 사용자가 확인한 서버).
        let conn = match crate::ssh_client::connect(&opts, crate::ssh_client::HostKeyPolicy::KnownOnly).await {
            Ok(c) => c,
            Err(e) => {
                log::warn!("Monitor {}: {}", sid, e);
                return;
            }
        };
        let handle = &conn.handle;
        let mut prev_cpu: Option<Vec<u64>> = None;
        let mut prev_net: Option<(u64, u64)> = None;
        // 연속으로 실패한 횟수. 서버 연결이 끊기면 명령이 계속 실패하므로 3번 연속이면 멈춘다
        // (예전에는 끊긴 뒤에도 2초마다 0% 값을 계속 보냈음)
        let mut failures = 0;

        loop {
            // Collect all stats in one SSH session
            let stat = match exec_command(handle, "cat /proc/stat").await {
                Ok(s) => {
                    failures = 0;
                    s
                }
                Err(_) if handle.is_closed() => break,
                Err(_) => {
                    failures += 1;
                    if failures >= 3 {
                        break;
                    }
                    tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
                    continue;
                }
            };
            let meminfo = exec_command(handle, "cat /proc/meminfo").await.unwrap_or_default();
            let df = exec_command(handle, "df -BG /").await.unwrap_or_default();
            let net_dev = exec_command(handle, "cat /proc/net/dev").await.unwrap_or_default();
            let uptime_raw = exec_command(handle, "cat /proc/uptime").await.unwrap_or_default();
            let loadavg = exec_command(handle, "cat /proc/loadavg").await.unwrap_or_default();

            // Parse CPU
            let curr_cpu = parse_cpu_stats(&stat);
            let cpu_percent = if let (Some(prev), Some(curr)) = (&prev_cpu, &curr_cpu) {
                calc_cpu_percent(prev, curr)
            } else {
                0.0
            };
            prev_cpu = curr_cpu;

            // Parse memory
            let (mem_total_mb, mem_used_mb) = parse_meminfo(&meminfo);
            let mem_percent = if mem_total_mb > 0 {
                (mem_used_mb as f64 / mem_total_mb as f64 * 100.0).min(100.0)
            } else {
                0.0
            };

            // Parse disk
            let (disk_total_gb, disk_used_gb) = parse_df(&df);
            let disk_percent = if disk_total_gb > 0.0 {
                (disk_used_gb / disk_total_gb * 100.0).min(100.0)
            } else {
                0.0
            };

            // Parse network
            let (rx, tx) = parse_net_dev(&net_dev);
            let (net_rx_speed, net_tx_speed) = if let Some((prev_rx, prev_tx)) = prev_net {
                (
                    (rx.saturating_sub(prev_rx) as f64) / 2.0,
                    (tx.saturating_sub(prev_tx) as f64) / 2.0,
                )
            } else {
                (0.0, 0.0)
            };
            prev_net = Some((rx, tx));

            // Parse uptime
            let (uptime, _) = parse_uptime(&uptime_raw);
            let load_avg = loadavg
                .split_whitespace()
                .take(3)
                .collect::<Vec<&str>>()
                .join(" ");

            let data = MonitorData {
                session_id: sid.clone(),
                cpu_percent,
                mem_total_mb,
                mem_used_mb,
                mem_percent,
                disk_total_gb,
                disk_used_gb,
                disk_percent,
                net_rx_bytes: rx,
                net_tx_bytes: tx,
                net_rx_speed,
                net_tx_speed,
                load_avg,
                uptime,
            };

            if app_handle.emit("monitor-data", &data).is_err() {
                break;
            }

            tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
        }
    });

    // 같은 탭의 이전 작업이 남아 있으면 멈추고 바꾼다 (고아 작업 방지)
    if let Some(old) = manager.tasks.insert(session_id, task) {
        old.abort();
    }

    Ok(true)
}

#[tauri::command]
pub async fn stop_monitor(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    let mut manager = state.monitor_manager.lock().await;
    if let Some(task) = manager.tasks.remove(&session_id) {
        task.abort();
    }
    Ok(())
}
