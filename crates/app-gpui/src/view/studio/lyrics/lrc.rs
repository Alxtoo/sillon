use std::{fs::File, io::Read, path::Path, sync::Arc};

const MAX_BYTES: usize = 256 * 1024;
const MAX_CUES: usize = 4096;
const TOO_LARGE: &str = "Use an LRC file up to 256 KiB with at most 4096 timestamps.";
const UNREADABLE: &str = "Could not read the file. Choose a local UTF-8 .lrc file.";

#[derive(Debug)]
pub(super) struct Line {
    pub seconds: f64,
    pub text: Arc<str>,
}

pub(super) fn load(path: &Path) -> Result<Vec<Line>, &'static str> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lrc"))
    {
        return Err("Choose a file with the .lrc extension.");
    }
    let file = File::open(path).map_err(|_| UNREADABLE)?;
    if !file.metadata().is_ok_and(|info| info.is_file()) {
        return Err(UNREADABLE);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNREADABLE)?;
    if bytes.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    parse(std::str::from_utf8(&bytes).map_err(|_| UNREADABLE)?)
}

fn timestamp(tag: &str) -> Option<i64> {
    let (minutes, rest) = tag.split_once(':')?;
    let (seconds, fraction) = match rest.split_once(['.', ':']) {
        Some((seconds, fraction)) if (1..=3).contains(&fraction.len()) => (seconds, fraction),
        Some(_) => return None,
        None => (rest, "0"),
    };
    if minutes.len() > 5
        || seconds.len() != 2
        || ![minutes, seconds, fraction]
            .iter()
            .all(|n| n.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let minutes = minutes.parse::<i64>().ok()?;
    let seconds = seconds.parse::<i64>().ok()?;
    let millis = fraction.parse::<i64>().ok()? * 10_i64.pow(3 - fraction.len() as u32);
    (seconds < 60).then_some((minutes * 60 + seconds) * 1000 + millis)
}

fn parse(input: &str) -> Result<Vec<Line>, &'static str> {
    if input
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(UNREADABLE);
    }
    let mut offset = 0;
    let mut cues = Vec::new();
    for row in input.trim_start_matches('\u{feff}').lines() {
        let mut text = row.trim();
        if let Some((name, value)) = text
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.split_once(':'))
            && name.eq_ignore_ascii_case("offset")
        {
            offset = value
                .trim()
                .parse::<i32>()
                .map_err(|_| "Invalid LRC offset. Use signed milliseconds.")?;
            continue;
        }
        let mut times = Vec::new();
        while let Some((tag, rest)) = text.strip_prefix('[').and_then(|s| s.split_once(']'))
            && let Some(ms) = timestamp(tag)
        {
            if cues.len() + times.len() == MAX_CUES {
                return Err(TOO_LARGE);
            }
            times.push(ms);
            text = rest.trim_start();
        }
        if times.is_empty() {
            continue;
        }
        if text.len() > 1024 {
            return Err("Use shorter lyric lines (up to 1024 UTF-8 bytes each).");
        }
        let text = Arc::<str>::from(text);
        cues.extend(times.into_iter().map(|ms| (ms, text.clone())));
    }
    // A positive LRC offset advances the words. Keep the latest cue at or before zero.
    cues.sort_by_key(|(ms, _)| *ms);
    let mut lines: Vec<Line> = Vec::new();
    for (ms, text) in cues {
        let seconds = (ms - i64::from(offset)).max(0) as f64 / 1000.;
        if lines.last().is_some_and(|line| line.seconds == seconds) {
            lines.pop();
        }
        lines.push(Line { seconds, text });
    }
    if lines.iter().all(|line| line.text.is_empty()) {
        return Err("No timed lyrics found. Use lines like [00:12.50] words.");
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_repeats_fractional_precision_sorting_and_breaks() {
        let lines = parse("\u{feff}[ar:Sample]\r\n[0:08:50][00:03.125] echo\r\n[00:02.5]old\n[00:02.50]new\n[0:04]\n[00:00.01]a\n[00:00.05]b\n[offset:+125]").unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|l| (l.seconds, l.text.as_ref()))
                .collect::<Vec<_>>(),
            [
                (0., "b"),
                (2.375, "new"),
                (3., "echo"),
                (3.875, ""),
                (8.375, "echo")
            ]
        );
        assert_eq!(
            parse("[offset:-250]\n[01:01] blue").unwrap()[0].seconds,
            61.25
        );
    }

    #[test]
    fn invalid_or_excessive_input_is_bounded() {
        for input in [
            "",
            "[ti:Sample]",
            "[00:02]   ",
            "[1:61] a",
            "[0:00.] a",
            "[00:11.1111] a",
            "[00:00]a\0",
            "[99999999999999999999:00]a",
            "[offset:+x]\n[00:00]a",
        ] {
            assert!(parse(input).is_err(), "{input:?}");
        }
        assert_eq!(parse("[bad]\n[00:08]été").unwrap()[0].text.as_ref(), "été");
        assert!(parse(&format!("[00:01]{}", "a".repeat(1025))).is_err());
        assert_eq!(
            parse(&format!("{}a", "[0:01]".repeat(MAX_CUES + 1))).unwrap_err(),
            TOO_LARGE
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.LRC");
        for invalid in [vec![0xff], vec![b'a'; MAX_BYTES + 1]] {
            std::fs::write(&file, invalid).unwrap();
            assert!(load(&file).is_err());
        }
        assert!(load(&dir.path().join("missing.lrc")).is_err());
    }
}
