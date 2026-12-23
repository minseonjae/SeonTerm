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
    pub mem_percent: f64,
    pub disk_percent: f64,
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

/// 한 번에 실행하는 수집 명령. 결과는 SECTION 줄로 나눈다.
/// 서버의 로그인 셸이 그대로 실행하므로 셸마다 다른 문법(csh에는 없는 "2>" 등)은 쓰지 않는다. 오류 출력은 받지 않아 버려진다
const SECTION: &str = "@@SEONTERM@@";
const STATS_CMD: &str = "cat /proc/stat; echo @@SEONTERM@@; cat /proc/meminfo; echo @@SEONTERM@@; \
df -Pk /; echo @@SEONTERM@@; cat /proc/net/dev; echo @@SEONTERM@@; \
cat /proc/uptime; echo @@SEONTERM@@; cat /proc/loadavg";

/// /proc/stat의 cpu 줄 (user, nice, system, idle, iowait, irq, softirq, steal).
/// 뒤의 guest·guest_nice는 이미 user·nice에 들어 있으므로 더하지 않는다
fn parse_cpu_stats(stat_output: &str) -> Option<Vec<u64>> {
    for line in stat_output.lines() {
        if line.starts_with("cpu ") {
            let parts: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .take(8)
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
    let mut available: Option<u64> = None;
    let (mut free_kb, mut buffers_kb, mut cached_kb) = (0u64, 0u64, 0u64);
    let value = |line: &str| line.split_whitespace().nth(1).and_then(|s| s.parse::<u64>().ok());

    for line in meminfo.lines() {
        if line.starts_with("MemTotal:") {
            total_kb = value(line).unwrap_or(0);
        } else if line.starts_with("MemAvailable:") {
            available = value(line);
        } else if line.starts_with("MemFree:") {
            free_kb = value(line).unwrap_or(0);
        } else if line.starts_with("Buffers:") {
            buffers_kb = value(line).unwrap_or(0);
        } else if line.starts_with("Cached:") {
            cached_kb = value(line).unwrap_or(0);
        }
    }
    // MemAvailable은 커널 3.14부터 있다. 없는 옛 커널(CentOS 6 등)은 free 명령처럼 MemFree + Buffers + Cached로 어림한다
    // (예전에는 0으로 읽혀 메모리가 항상 100%로 나왔음)
    let available_kb = available.unwrap_or_else(|| free_kb.saturating_add(buffers_kb).saturating_add(cached_kb));
    let total_mb = total_kb / 1024;
    let used_mb = total_kb.saturating_sub(available_kb) / 1024;
    (total_mb, used_mb)
}

/// `df -Pk /` 결과에서 (전체, 사용) 크기를 KB로 읽는다.
/// -P(POSIX 형식)는 GNU·BusyBox 모두 받고 장치 이름이 길어도 한 줄로 나온다. KB 단위라 작은 디스크도 정확하다
/// (예전의 -BG는 BusyBox에서 안 되고, GB로 올림해서 작은 디스크가 부정확했음)
fn parse_df(df_output: &str) -> (f64, f64) {
    // Filesystem 1024-blocks Used Available Capacity Mounted on
    for line in df_output.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 4 {
            let total = parts[1].parse::<f64>().unwrap_or(0.0);
            let used = parts[2].parse::<f64>().unwrap_or(0.0);
            return (total, used);
        }
    }
    (0.0, 0.0)
}

/// 네트워크 합산에서 뺄 가상 장치. 여기로 지나는 통신은 물리 장치에도 잡히므로 더하면 속도가 부풀려진다.
/// 이름으로 확실히 알 수 있는 것만 뺀다: 루프백, Docker 브리지(docker0, br-<id>), 컨테이너 veth, libvirt 브리지(virbr0)
fn is_virtual_net(name: &str) -> bool {
    name == "lo" || ["docker", "br-", "veth", "virbr"].iter().any(|p| name.starts_with(p))
}

fn parse_net_dev(net_output: &str) -> (u64, u64) {
    let mut rx_total = 0u64;
    let mut tx_total = 0u64;

    for line in net_output.lines() {
        let line = line.trim();
        if let Some(pos) = line.find(':') {
            if is_virtual_net(line[..pos].trim()) {
                continue;
            }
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

/// /proc/uptime ("12345.67 98765.43") → "1d 2h 3m"
fn parse_uptime(uptime_output: &str) -> String {
    uptime_output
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
        .unwrap_or_else(|| "N/A".to_string())
}

#[tauri::command]
pub async fn start_monitor(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    session_id: String,
    opts: crate::ssh_client::ConnectOpts,
) -> Result<(), String> {
    // 접속까지 모두 작업 안에서 하고, 작업은 접속을 기다리기 전에 바로 등록한다.
    // 그래야 접속하는 몇 초 사이에 탭이 닫혀도 stop_monitor가 이 작업을 찾아 멈출 수 있다.
    let mut manager = state.monitor_manager.lock().await;
    if manager.tasks.get(&session_id).is_some_and(|t| !t.is_finished()) {
        return Ok(()); // 이미 모니터링 중
    }

    let sid = session_id.clone();
    let app_handle = app.clone();

    let task = tokio::spawn(async move {
        run_monitor(&app_handle, &sid, &opts).await;
        // 어떤 이유로든 끝나면 화면에 알려서 굳은 값을 지우게 한다
        let _ = app_handle.emit("monitor-stopped", &sid);
    });

    // 같은 탭의 이전 작업이 남아 있으면 멈추고 바꾼다 (고아 작업 방지)
    if let Some(old) = manager.tasks.insert(session_id, task) {
        old.abort();
    }

    Ok(())
}

/// 모니터링 본체: 접속한 뒤 2초마다 값을 보낸다. 끊기거나 Linux가 아닌 서버면 돌아온다
async fn run_monitor(app_handle: &tauri::AppHandle, sid: &str, opts: &crate::ssh_client::ConnectOpts) {
    {
        let sid = sid.to_string();
        // 모니터링 전용 SSH 연결 (SFTP와 같은 호환 접속 모듈).
        // known_hosts에 이미 있는 서버만 접속한다 (터미널 로그인 때 사용자가 확인한 서버).
        let conn = match crate::ssh_client::connect(opts, crate::ssh_client::HostKeyPolicy::KnownOnly).await {
            Ok(c) => c,
            Err(e) => {
                dlog!("Monitor {}: {}", sid, e);
                return;
            }
        };
        let handle = &conn.handle;
        let mut prev_cpu: Option<Vec<u64>> = None;
        // 직전 네트워크 누적값과 잰 시각 (속도 = 차이 / 실제 경과 시간)
        let mut prev_net: Option<(u64, u64, std::time::Instant)> = None;
        // 연속으로 실패한 횟수. 서버 연결이 끊기면 명령이 계속 실패하므로 3번 연속이면 멈춘다
        // (예전에는 끊긴 뒤에도 2초마다 0% 값을 계속 보냈음)
        let mut failures = 0;

        loop {
            // 명령 하나로 모두 모은다 (예전에는 2초마다 채널 6개를 열었음)
            // 명령이 응답 없이 멈추면 값이 굳으므로 15초 제한을 둔다
            let result = match tokio::time::timeout(std::time::Duration::from_secs(15), exec_command(handle, STATS_CMD)).await {
                Ok(r) => r,
                Err(_) => Err(anyhow::anyhow!("timed out")),
            };
            let out = match result {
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
            // 구분 표시는 echo가 찍은 한 줄이라, 나누면 다음 부분 맨 앞에 그 줄바꿈이 남는다. 떼지 않으면 빈 줄이
            // 첫 줄이 되어, 첫 줄로 읽는 가동 시간과 제목 한 줄을 건너뛰는 디스크 값을 읽지 못한다
            let mut parts = out.split(SECTION);
            let mut next = || parts.next().unwrap_or("").trim_start_matches(['\r', '\n']);
            let (stat, meminfo, df, net_dev, uptime_raw, loadavg) = (next(), next(), next(), next(), next(), next());

            // Parse CPU — /proc/stat이 없으면 Linux가 아닌 서버(macOS, BSD, 네트워크 장비)이므로 멈춘다
            let curr_cpu = parse_cpu_stats(stat);
            if curr_cpu.is_none() {
                dlog!("Monitor {}: /proc/stat not available, stopping", sid);
                break;
            }
            let cpu_percent = if let (Some(prev), Some(curr)) = (&prev_cpu, &curr_cpu) {
                calc_cpu_percent(prev, curr)
            } else {
                0.0
            };
            prev_cpu = curr_cpu;

            // Parse memory
            let (mem_total_mb, mem_used_mb) = parse_meminfo(meminfo);
            let mem_percent = if mem_total_mb > 0 {
                (mem_used_mb as f64 / mem_total_mb as f64 * 100.0).min(100.0)
            } else {
                0.0
            };

            // Parse disk
            let (disk_total_kb, disk_used_kb) = parse_df(df);
            let disk_percent = if disk_total_kb > 0.0 {
                (disk_used_kb / disk_total_kb * 100.0).min(100.0)
            } else {
                0.0
            };

            // Parse network
            let (rx, tx) = parse_net_dev(net_dev);
            let now = std::time::Instant::now();
            let (net_rx_speed, net_tx_speed) = match prev_net {
                Some((prev_rx, prev_tx, at)) => {
                    let secs = now.duration_since(at).as_secs_f64().max(0.001);
                    (rx.saturating_sub(prev_rx) as f64 / secs, tx.saturating_sub(prev_tx) as f64 / secs)
                }
                None => (0.0, 0.0),
            };
            prev_net = Some((rx, tx, now));

            let uptime = parse_uptime(uptime_raw);
            let load_avg = loadavg
                .split_whitespace()
                .take(3)
                .collect::<Vec<&str>>()
                .join(" ");

            let data = MonitorData {
                session_id: sid.clone(),
                cpu_percent,
                mem_percent,
                disk_percent,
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
    }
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
