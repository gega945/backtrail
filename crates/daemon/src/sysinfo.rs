pub fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| parse_rss_kb(&s))
        .unwrap_or(0)
}

fn parse_rss_kb(status: &str) -> Option<u64> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
}

pub fn max_user_watches() -> Option<u64> {
    std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
        .ok()
        .and_then(|s| s.trim().parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vmrss_line() {
        assert_eq!(
            parse_rss_kb("Name:\tx\nVmRSS:\t  1234 kB\nThreads:\t1\n"),
            Some(1234)
        );
        assert_eq!(parse_rss_kb("Name:\tx\n"), None);
    }

    #[test]
    fn own_rss_is_nonzero() {
        assert!(rss_kb() > 0);
    }
}
