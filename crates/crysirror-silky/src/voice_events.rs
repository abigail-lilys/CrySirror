//! Shared MES VO framing, link validation and scheduling. Payloads are profile-owned.
use anyhow::{Context, Result, bail, ensure};
pub(crate) const BYTE_LIMIT: usize = 256 << 10;

#[derive(Debug)]
pub(crate) struct Event<T> {
    pub enabled: bool,
    pub next: Option<usize>,
    pub time: u32,
    pub effect: T,
}

pub(crate) fn word(bytes: &mut &[u8]) -> Result<i32> {
    let (field, tail) = bytes.split_at_checked(4).context("short VO integer")?;
    *bytes = tail;
    Ok(i32::from_le_bytes(field.try_into()?))
}

pub(crate) fn member(bytes: &mut &[u8]) -> Result<Vec<u8>> {
    let (field, tail) = bytes
        .split_at_checked(260)
        .context("short VO resource field")?;
    let end = field
        .iter()
        .position(|&c| c == 0)
        .context("unterminated VO resource name")?;
    *bytes = tail;
    Ok(field[..end].to_vec())
}

pub(crate) fn parse<T>(
    mut bytes: &[u8],
    effect: impl Fn(i32, &mut &[u8]) -> Result<T>,
) -> Result<Vec<Event<T>>> {
    ensure!(bytes.len() <= BYTE_LIMIT, "oversized VO member");
    let count = usize::try_from(word(&mut bytes)?)?;
    // Every record has a 16-byte header before its type-specific payload.
    ensure!(count <= bytes.len() / 16, "VO count exceeds available data");
    let mut events = Vec::with_capacity(count);
    for index in 0..count {
        let kind = word(&mut bytes)?;
        let enabled = word(&mut bytes)? != 0;
        let link = word(&mut bytes)?;
        let next = if link == -1 {
            None
        } else {
            let target = usize::try_from(link).context("negative VO link")?;
            ensure!(target < count, "invalid VO link {index} -> {target}");
            Some(target)
        };
        let time = u32::try_from(word(&mut bytes)?).context("negative VO timestamp")?;
        let effect = effect(kind, &mut bytes)
            .with_context(|| format!("VO type {kind} at record {index}"))?;
        events.push(Event {
            enabled,
            next,
            time,
            effect,
        });
    }
    ensure!(bytes.is_empty(), "trailing VO bytes");
    // The native message-exit routine follows links to their terminal record.
    // Detect cycles before admitting the track, including backward links.
    let mut mark = vec![0u8; count];
    for source in 0..count {
        let mut at = Some(source);
        while let Some(i) = at {
            match mark[i] {
                2 => break,
                1 => bail!("cyclic VO link at record {i}"),
                _ => {
                    mark[i] = 1;
                    at = events[i].next;
                }
            }
        }
        at = Some(source);
        while let Some(i) = at {
            if mark[i] != 1 {
                break;
            }
            mark[i] = 2;
            at = events[i].next;
        }
    }
    Ok(events)
}
pub(crate) fn enabled<T>(events: &[Event<T>], applied: &[bool]) -> Vec<bool> {
    let mut enabled: Vec<_> = events.iter().map(|e| e.enabled).collect();
    let mut work: Vec<_> = (0..events.len()).filter(|&i| enabled[i]).collect();
    while let Some(i) = work.pop() {
        if applied[i]
            && let Some(link) = events[i].next
            && !enabled[link]
        {
            enabled[link] = true;
            work.push(link);
        }
    }
    enabled
}

/// Commit links immediately on exit. During playback a pending fade may
/// defer a link until the next tick. An earlier target waits for a new scan.
pub(crate) fn schedule<T>(
    events: &[Event<T>],
    applied: &[bool],
    elapsed: u64,
    finish: bool,
    mut apply: impl FnMut(usize, bool, bool) -> Result<bool>,
) -> Result<bool> {
    ensure!(applied.len() == events.len(), "VO cursor length mismatch");
    let mut enabled = enabled(events, applied);
    let mut changed = false;
    if finish {
        let mut visited = vec![false; events.len()];
        for root in 0..events.len() {
            if !enabled[root] {
                continue;
            }
            let mut at = Some(root);
            while let Some(i) = at {
                if visited[i] {
                    break;
                }
                visited[i] = true;
                apply(i, applied[i], true)?;
                changed |= !applied[i];
                at = events[i].next;
            }
        }
    } else {
        for (i, e) in events.iter().enumerate() {
            if enabled[i] && !applied[i] && elapsed >= u64::from(e.time) {
                if apply(i, false, false)?
                    && let Some(link) = e.next
                {
                    enabled[link] = true;
                }
                changed = true;
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(fields: &[i32]) -> Vec<u8> {
        fields.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn byte_limit_is_inclusive_and_counts_are_bounded_before_decoding() -> Result<()> {
        let mut bytes = words(&[1, 9, 1, -1, 0]);
        let size = BYTE_LIMIT - bytes.len();
        let payload = |kind, cursor: &mut &[u8]| {
            ensure!(kind == 9 && cursor.len() == size, "unexpected payload");
            *cursor = &[];
            Ok(())
        };
        bytes.resize(BYTE_LIMIT, 0);
        assert_eq!(parse(&bytes, payload)?.len(), 1);
        bytes.push(0);
        for invalid in [
            bytes,
            words(&[-1]),
            words(&[i32::MAX]),
            words(&[2, 1, 1, -1, 0]),
        ] {
            assert!(parse::<()>(&invalid, |_, _| panic!("invalid framing")).is_err());
        }
        Ok(())
    }

    #[test]
    fn even_unreachable_link_cycles_are_invalid() {
        let bytes = words(&[3, 1, 1, -1, 0, 1, 0, 2, 0, 1, 0, 1, 0]);
        let err = parse(&bytes, |_, _| Ok(())).unwrap_err();
        assert!(err.to_string().contains("cyclic VO link"));
    }

    #[test]
    fn delayed_forward_link_and_backward_link_share_a_single_terminal() -> Result<()> {
        // Two roots at 10 ms. The first is fading, the second points backwards.
        let bytes = words(&[4, 1, 1, 3, 10, 1, 0, 3, 10, 1, 1, 1, 10, 1, 0, -1, 10]);
        let events = parse(&bytes, |_, _| Ok(()))?;
        let mut done = [false; 4];
        assert!(schedule(&events, &[], 10, false, |_, _, _| unreachable!()).is_err());
        assert!(!schedule(
            &events,
            &done,
            9,
            false,
            |_, _, _| unreachable!()
        )?);
        for expected in [&[0, 2][..], &[0, 1, 3][..], &[]] {
            let mut visited = Vec::new();
            let previous = done;
            let changed = schedule(&events, &previous, 10, false, |i, old, exit| {
                assert!(!old && !exit && !done[i]);
                visited.push(i);
                done[i] = i != 0 || done[2];
                Ok(done[i])
            })?;
            assert_eq!(visited, expected);
            assert_eq!(changed, !expected.is_empty());
        }
        for finished in [false, true] {
            let mut visited = Vec::new();
            let changed = schedule(&events, &[finished; 4], 0, true, |i, old, exit| {
                assert!(exit && old == finished);
                visited.push(i);
                Ok(true)
            })?;
            assert_eq!(changed, !finished);
            assert_eq!(visited, if finished { [0, 3, 1, 2] } else { [0, 3, 2, 1] });
        }
        Ok(())
    }
}
