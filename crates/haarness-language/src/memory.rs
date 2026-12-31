//! What the running language servers hold in memory, and which of them stop
//! when that is more than the limit.
//!
//! A server is rarely one process: a launcher starts the real server, which
//! starts workers of its own. So each is measured as a whole: its first
//! process, everything below it, and on Unix whatever else still runs in the
//! process group Pengby gave it, which a worker handed to launchd or init
//! never leaves. The numbers are resident memory as the system's own process
//! table gives it. A table that cannot be read, or not in time, measures
//! nothing, and then the limit is not enforced: a language server is optional
//! help, never a reason to hold up an edit.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// How long reading the process table may take.
#[cfg(not(windows))]
const MEASURE_WITHIN: Duration = Duration::from_secs(3);
/// PowerShell alone takes a second or more to start.
#[cfg(windows)]
const MEASURE_WITHIN: Duration = Duration::from_secs(10);

/// One process of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Process {
    pid: u32,
    parent: u32,
    /// Its process group, where the system has them.
    group: Option<u32>,
    kib: u64,
}

/// The resident memory, in KiB, of each process tree `leaders` start;
/// `None` when the process table could not be read in time.
pub(crate) async fn held_by(leaders: &[u32]) -> Option<HashMap<u32, u64>> {
    if leaders.is_empty() {
        return Some(HashMap::new());
    }
    let table = tokio::time::timeout(MEASURE_WITHIN, table()).await;
    let table = table.ok().flatten().filter(|table| !table.is_empty())?;
    Some(
        leaders
            .iter()
            .map(|leader| (*leader, tree_kib(&table, *leader)))
            .collect(),
    )
}

/// What `leader`, every process below it and every other member of the
/// process group it leads hold together, each counted once.
fn tree_kib(table: &[Process], leader: u32) -> u64 {
    let mut counted = HashSet::new();
    let mut waiting: Vec<u32> = table
        .iter()
        .filter(|process| process.pid == leader || process.group == Some(leader))
        .map(|process| process.pid)
        .collect();
    let mut total = 0_u64;
    while let Some(pid) = waiting.pop() {
        // A table read while processes come and go could hold a loop.
        if !counted.insert(pid) {
            continue;
        }
        for process in table {
            if process.pid == pid {
                total = total.saturating_add(process.kib);
            } else if process.parent == pid {
                waiting.push(process.pid);
            }
        }
    }
    total
}

#[cfg(target_os = "linux")]
async fn table() -> Option<Vec<Process>> {
    // Read directly, so a container without `ps` is measured too.
    let read = tokio::task::spawn_blocking(proc_table).await.ok().flatten();
    match read {
        Some(table) => Some(table),
        None => ps_table().await,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
async fn table() -> Option<Vec<Process>> {
    ps_table().await
}

#[cfg(windows)]
async fn table() -> Option<Vec<Process>> {
    let mut command = tokio::process::Command::new("powershell.exe");
    haarness_protocol::process::without_window(command.as_std_mut());
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Get-CimInstance Win32_Process | ForEach-Object { '{0} {1} {2}' -f $_.ProcessId, $_.ParentProcessId, $_.WorkingSetSize }",
    ]);
    Some(parse_working_sets(&output_of(command).await?))
}

#[cfg(not(any(unix, windows)))]
async fn table() -> Option<Vec<Process>> {
    None
}

/// The system's own `ps`, whatever the PATH says.
#[cfg(unix)]
async fn ps_table() -> Option<Vec<Process>> {
    let mut command = tokio::process::Command::new("/bin/ps");
    command.args([
        "-A", "-o", "pid=", "-o", "ppid=", "-o", "pgid=", "-o", "rss=",
    ]);
    Some(parse_ps(&output_of(command).await?))
}

/// What `command` prints when it succeeds; stopped if the caller gives up.
#[cfg(any(unix, windows))]
async fn output_of(mut command: tokio::process::Command) -> Option<String> {
    for name in haarness_core::private_env_names() {
        command.env_remove(name);
    }
    let output = command
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `pid ppid pgid rss` lines, the last in KiB.
#[cfg_attr(not(unix), allow(dead_code))]
fn parse_ps(listing: &str) -> Vec<Process> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some(Process {
                pid: fields.next()?.parse().ok()?,
                parent: fields.next()?.parse().ok()?,
                group: Some(fields.next()?.parse().ok()?),
                kib: fields.next()?.parse().ok()?,
            })
        })
        .collect()
}

/// `pid parent bytes` lines.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_working_sets(listing: &str) -> Vec<Process> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some(Process {
                pid: fields.next()?.parse().ok()?,
                parent: fields.next()?.parse().ok()?,
                group: None,
                kib: fields.next()?.parse::<u64>().ok()? / 1_024,
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn proc_table() -> Option<Vec<Process>> {
    let mut table = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        // One that ended since the folder was listed is not there to read.
        if let Ok(status) = std::fs::read_to_string(entry.path().join("status"))
            && let Some(process) = parse_proc_status(pid, &status)
        {
            table.push(process);
        }
    }
    (!table.is_empty()).then_some(table)
}

/// `/proc/<pid>/status`. A kernel thread has no `VmRSS` and holds nothing;
/// `NSpgid` lists the group as each process namespace numbers it, the one
/// `/proc` is read from first.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_status(pid: u32, status: &str) -> Option<Process> {
    let field = |name: &str| {
        status.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key == name).then(|| value.split_whitespace().next())?
        })
    };
    Some(Process {
        pid,
        parent: field("PPid")?.parse().ok()?,
        group: field("NSpgid").and_then(|group| group.parse().ok()),
        kib: field("VmRSS").map_or(Some(0), |kib| kib.parse().ok())?,
    })
}

/// A running language server, as the limit sees it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tenant {
    pub(crate) kib: u64,
    pub(crate) doing: Doing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Doing {
    /// Nothing, for this long.
    Resting(Duration),
    /// Answering a call.
    Working,
    /// A call has waited on it for so long, without a word from it, that it
    /// will not answer.
    Stuck,
}

/// Which of `tenants` to stop so the rest fit in `limit_kib`: those resting
/// for at least `rested`, the one unused longest first, and only as many as
/// it takes. A server at work is never one of them, unless it is stuck and
/// takes more than the whole limit by itself.
pub(crate) fn over_limit(tenants: &[Tenant], limit_kib: u64, rested: Duration) -> Vec<usize> {
    let mut total = tenants
        .iter()
        .fold(0_u64, |total, tenant| total.saturating_add(tenant.kib));
    let mut resting: Vec<(Duration, usize)> = tenants
        .iter()
        .enumerate()
        .filter_map(|(index, tenant)| match tenant.doing {
            Doing::Resting(since) if since >= rested => Some((since, index)),
            _ => None,
        })
        .collect();
    resting.sort_by_key(|(since, _)| std::cmp::Reverse(*since));
    let stuck = tenants
        .iter()
        .enumerate()
        .filter(|(_, tenant)| tenant.doing == Doing::Stuck && tenant.kib > limit_kib)
        .map(|(index, _)| index);
    let mut stopping = Vec::new();
    for index in stuck.chain(resting.into_iter().map(|(_, index)| index)) {
        if total <= limit_kib {
            break;
        }
        total = total.saturating_sub(tenants[index].kib);
        stopping.push(index);
    }
    stopping
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1_024;

    fn resting(mib: u64, seconds: u64) -> Tenant {
        Tenant {
            kib: mib * MIB,
            doing: Doing::Resting(Duration::from_secs(seconds)),
        }
    }

    fn at(mib: u64, doing: Doing) -> Tenant {
        Tenant {
            kib: mib * MIB,
            doing,
        }
    }

    #[test]
    fn a_server_is_measured_with_everything_it_started() {
        // 40 launched 41, which started 42; 43 lost its parent and still
        // runs in the group; 50 is another server and 60 someone else's.
        let table = parse_ps(
            "    1     0     1   9000\n   40     1    40    100\n   41    40    40   2000\n   42    41    42  30000\n   43     1    40      7\n   50     1    50    500\n   60     1    60 999999\nnot a row\n",
        );
        assert_eq!(table.len(), 7);
        assert_eq!(tree_kib(&table, 40), 32_107);
        assert_eq!(tree_kib(&table, 50), 500);
        assert_eq!(tree_kib(&table, 77), 0, "one that has ended holds nothing");
    }

    #[test]
    fn a_loop_in_the_table_is_counted_once() {
        let table = parse_ps("10 11 10 5\n11 10 10 6\n");
        assert_eq!(tree_kib(&table, 10), 11);
    }

    #[test]
    fn each_system_s_listing_reads_alike() {
        assert_eq!(
            parse_working_sets("4 0 1048576\r\n812 4 2097152\r\n\r\n"),
            [
                Process {
                    pid: 4,
                    parent: 0,
                    group: None,
                    kib: 1_024
                },
                Process {
                    pid: 812,
                    parent: 4,
                    group: None,
                    kib: 2_048
                },
            ]
        );
        let status = "Name:\tnode\nPid:\t31\nPPid:\t30\nNSpgid:\t30\t2\nVmHWM:\t  900 kB\nVmRSS:\t  640 kB\n";
        assert_eq!(
            parse_proc_status(31, status),
            Some(Process {
                pid: 31,
                parent: 30,
                group: Some(30),
                kib: 640
            })
        );
        assert_eq!(
            parse_proc_status(2, "Name:\tkthreadd\nPPid:\t0\n").map(|process| process.kib),
            Some(0)
        );
    }

    #[test]
    fn the_longest_unused_stop_first_and_only_as_many_as_it_takes() {
        let tenants = [
            resting(300, 5),
            resting(300, 90),
            resting(300, 40),
            at(300, Doing::Working),
        ];
        let now = Duration::ZERO;
        assert!(over_limit(&tenants, 1_200 * MIB, now).is_empty());
        assert_eq!(over_limit(&tenants, 1_000 * MIB, now), [1]);
        assert_eq!(over_limit(&tenants, 700 * MIB, now), [1, 2]);
        // What works stays, even when the rest is not enough.
        assert_eq!(over_limit(&tenants, 100 * MIB, now), [1, 2, 0]);
        // One used a moment ago is left alone by a sweep that says so.
        let rested = Duration::from_secs(30);
        assert_eq!(over_limit(&tenants, 100 * MIB, rested), [1, 2]);
    }

    #[test]
    fn a_server_at_work_stops_only_when_stuck_and_too_large_by_itself() {
        let now = Duration::ZERO;
        let limit = 500 * MIB;
        assert!(over_limit(&[at(900, Doing::Working)], limit, now).is_empty());
        assert_eq!(over_limit(&[at(900, Doing::Stuck)], limit, now), [0]);
        assert_eq!(
            over_limit(&[at(400, Doing::Stuck), resting(200, 1)], limit, now),
            [1],
            "stuck but within the limit by itself: the idle one makes room"
        );
        // Stopping the stuck one is enough, so the idle one stays.
        assert_eq!(
            over_limit(&[resting(200, 1), at(900, Doing::Stuck)], limit, now),
            [1]
        );
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn this_process_holds_some_memory() {
        let own = std::process::id();
        let held = held_by(&[own]).await.expect("the process table reads");
        assert!(held[&own] > 500, "{held:?}");
        assert!(held_by(&[]).await.unwrap().is_empty());
    }
}
