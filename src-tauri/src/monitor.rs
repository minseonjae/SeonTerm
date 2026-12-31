use std::collections::HashMap;
use std::time::{Duration, Instant};

use russh::client::Handle;
use russh::ChannelMsg;
use serde::Serialize;
use tauri::Emitter;
use tokio::task::JoinHandle;

use crate::ssh_client::{self, CheckingHandler, ConnectOpts, HostKeyPolicy};
use crate::AppState;

#[derive(Serialize)]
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

/// 모니터링 중인 세션 id → 작업
pub type MonitorManager = HashMap<String, JoinHandle<()>>;

/// 서버에서 명령을 실행하고 출력을 돌려준다
async fn exec_command(handle: &Handle<CheckingHandler>, cmd: &str) -> Result<String, russh::Error> {
    let mut channel = handle.channel_open_session().await?;
    channel.exec(true, cmd).await?;

    let mut output = String::new();
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Data { data }) => {
                output.push_str(&String::from_utf8_lossy(&data));
            }
            // 명령 실행을 거절했다: 실행을 받지 않는 장비이거나, 서버가 잠깐 프로세스를 만들지 못한 것 → 실패 한 번으로 센다.
            // 거절당한 채널은 서버가 닫지 않는다. 그대로 두면 쌓여서 서버의 채널 수 제한에 걸린다
            Some(ChannelMsg::Failure) => {
                let _ = channel.close().await;
                return Err(russh::Error::RequestDenied);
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
fn parse_cpu_stats(stat: &str) -> Option<Vec<u64>> {
    stat.lines()
        .filter(|l| l.starts_with("cpu "))
        .map(|l| l.split_whitespace().skip(1).take(8).filter_map(|s| s.parse().ok()).collect::<Vec<u64>>())
        .find(|parts| parts.len() >= 4)
}

fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        return 0.0;
    }
    (part as f64 / whole as f64 * 100.0).min(100.0)
}

fn calc_cpu_percent(prev: &[u64], curr: &[u64]) -> f64 {
    let total = |v: &[u64]| v.iter().sum::<u64>();
    let idle = |v: &[u64]| v.iter().skip(3).take(2).sum::<u64>(); // idle + iowait
    let diff = total(curr).saturating_sub(total(prev));
    percent(diff.saturating_sub(idle(curr).saturating_sub(idle(prev))), diff)
}

fn parse_meminfo(meminfo: &str) -> f64 {
    let kb = |name: &str| meminfo.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse::<u64>().ok());
    let total = kb("MemTotal:").unwrap_or(0);
    // MemAvailable은 커널 3.14부터 있다. 없는 옛 커널(CentOS 6 등)은 free 명령처럼 MemFree + Buffers + Cached로 어림한다
    // (예전에는 0으로 읽혀 메모리가 항상 100%로 나왔음)
    let rough = || ["MemFree:", "Buffers:", "Cached:"].into_iter().filter_map(kb).fold(0, u64::saturating_add);
    percent(total.saturating_sub(kb("MemAvailable:").unwrap_or_else(rough)), total)
}

/// `df -Pk /` 결과에서 디스크 사용률을 읽는다.
/// -P(POSIX 형식)는 GNU·BusyBox 모두 받고 장치 이름이 길어도 한 줄로 나온다. KB 단위라 작은 디스크도 정확하다
/// (예전의 -BG는 BusyBox에서 안 되고, GB로 올림해서 작은 디스크가 부정확했음)
fn parse_df(df: &str) -> f64 {
    // Filesystem 1024-blocks Used Available Capacity Mounted on
    let kb = |s: &str| s.parse().unwrap_or(0);
    let row = df.lines().skip(1).map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|p| p.len() >= 4);
    // 전체가 아니라 쓴 것 + 쓸 수 있는 것으로 나눈다: ext4는 5%쯤을 관리자용으로 남겨 두므로, 전체로 나누면 가득 차도 95%로 나온다 (df의 Use%도 같다)
    row.map_or(0.0, |p| percent(kb(p[2]), kb(p[2]) + kb(p[3])))
}

/// 네트워크 합산에서 뺄 가상 장치. 여기로 지나는 통신은 물리 장치에도 잡히므로 더하면 속도가 부풀려진다.
/// 이름으로 확실히 알 수 있는 것만 뺀다: 루프백, Docker 브리지(docker0, br-<id>), 컨테이너 veth, libvirt 브리지(virbr0)
fn is_virtual_net(name: &str) -> bool {
    name == "lo" || ["docker", "br-", "veth", "virbr"].iter().any(|p| name.starts_with(p))
}

fn parse_net_dev(net_dev: &str) -> (u64, u64) {
    let (mut rx, mut tx) = (0, 0);
    for (name, data) in net_dev.lines().filter_map(|l| l.split_once(':')) {
        let parts: Vec<&str> = data.split_whitespace().collect();
        if parts.len() >= 9 && !is_virtual_net(name.trim()) {
            rx += parts[0].parse::<u64>().unwrap_or(0);
            tx += parts[8].parse::<u64>().unwrap_or(0);
        }
    }
    (rx, tx)
}

/// /proc/uptime ("12345.67 98765.43") → "1d 2h 3m"
fn parse_uptime(uptime: &str) -> String {
    let Some(secs) = uptime.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) else {
        return "N/A".into();
    };
    let mins = secs as u64 / 60;
    match (mins / 1440, mins / 60 % 24, mins % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, m) => format!("{d}d {h}h {m}m"),
    }
}

#[tauri::command]
pub async fn start_monitor(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    session_id: String,
    opts: ConnectOpts,
) -> Result<(), String> {
    // 접속까지 모두 작업 안에서 하고, 작업은 접속을 기다리기 전에 바로 등록한다.
    // 그래야 접속하는 몇 초 사이에 탭이 닫혀도 stop_monitor가 이 작업을 찾아 멈출 수 있다.
    let mut manager = state.monitor_manager.lock().await;
    if manager.get(&session_id).is_some_and(|t| !t.is_finished()) {
        return Ok(()); // 이미 모니터링 중
    }

    let sid = session_id.clone();
    let task = tokio::spawn(async move {
        run_monitor(&app, &sid, &opts).await;
        // 어떤 이유로든 끝나면 화면에 알려서 굳은 값을 지우게 한다
        let _ = app.emit("monitor-stopped", &sid);
    });
    manager.insert(session_id, task);
    Ok(())
}

/// 모니터링 본체: 접속한 뒤 2초마다 값을 보낸다. 끊기거나 Linux가 아닌 서버면 돌아온다
async fn run_monitor(app: &tauri::AppHandle, sid: &str, opts: &ConnectOpts) {
    // 모니터링 전용 SSH 연결 (SFTP와 같은 호환 접속 모듈).
    // known_hosts에 이미 있는 서버만 접속한다 (터미널 로그인 때 사용자가 확인한 서버).
    let conn = match ssh_client::connect(opts, HostKeyPolicy::KnownOnly).await {
        Ok(c) => c,
        Err(e) => {
            dlog!("Monitor {}: {}", sid, e);
            return;
        }
    };
    let handle = &conn.handle;
    let mut prev_cpu: Option<Vec<u64>> = None;
    // 직전 네트워크 누적값과 잰 시각 (속도 = 차이 / 실제 경과 시간)
    let mut prev_net: Option<(u64, u64, Instant)> = None;
    // 연속으로 실패한 횟수. 서버 연결이 끊기면 명령이 계속 실패하므로 3번 연속이면 멈춘다
    // (예전에는 끊긴 뒤에도 2초마다 0% 값을 계속 보냈음)
    let mut failures = 0;

    loop {
        // 명령 하나로 모두 모은다 (예전에는 2초마다 채널 6개를 열었음)
        // 명령이 응답 없이 멈추면 값이 굳으므로 15초 제한을 둔다
        let out = match tokio::time::timeout(Duration::from_secs(15), exec_command(handle, STATS_CMD)).await {
            Ok(Ok(out)) => out,
            _ if handle.is_closed() => break,
            _ => {
                failures += 1;
                if failures >= 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        failures = 0;
        // 구분 표시는 echo가 찍은 한 줄이라, 나누면 다음 부분 맨 앞에 그 줄바꿈이 남는다. 떼지 않으면 빈 줄이
        // 첫 줄이 되어, 제목 한 줄을 건너뛰는 디스크 값을 읽지 못한다
        let mut parts = out.split(SECTION);
        let mut next = || parts.next().unwrap_or("").trim_start_matches(['\r', '\n']);
        let (stat, meminfo, df, net_dev, uptime, loadavg) = (next(), next(), next(), next(), next(), next());

        // /proc/stat이 없으면 Linux가 아닌 서버(macOS, BSD, 네트워크 장비)이므로 멈춘다
        let Some(cpu) = parse_cpu_stats(stat) else {
            dlog!("Monitor {}: /proc/stat not available, stopping", sid);
            break;
        };
        let cpu_percent = prev_cpu.as_ref().map_or(0.0, |prev| calc_cpu_percent(prev, &cpu));
        prev_cpu = Some(cpu);

        let (rx, tx) = parse_net_dev(net_dev);
        let now = Instant::now();
        let (net_rx_speed, net_tx_speed) = match prev_net {
            Some((prev_rx, prev_tx, at)) => {
                let secs = now.duration_since(at).as_secs_f64().max(0.001);
                (rx.saturating_sub(prev_rx) as f64 / secs, tx.saturating_sub(prev_tx) as f64 / secs)
            }
            None => (0.0, 0.0),
        };
        prev_net = Some((rx, tx, now));

        let data = MonitorData {
            session_id: sid.to_string(),
            cpu_percent,
            mem_percent: parse_meminfo(meminfo),
            disk_percent: parse_df(df),
            net_rx_speed,
            net_tx_speed,
            load_avg: loadavg.split_whitespace().take(3).collect::<Vec<_>>().join(" "),
            uptime: parse_uptime(uptime),
        };

        if app.emit("monitor-data", &data).is_err() {
            break;
        }

        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[tauri::command]
pub async fn stop_monitor(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    let mut manager = state.monitor_manager.lock().await;
    if let Some(task) = manager.remove(&session_id) {
        task.abort();
    }
    Ok(())
}
