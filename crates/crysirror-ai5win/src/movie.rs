//! VSD1 movies use a bounded reader for either a loose file or an ARC member.
use crate::engine::{Engine, Key, R};

pub(crate) fn stop(e: &Engine) {
    let mut io = e.io.borrow_mut();
    io.movie_playing = false;
    io.movie_range = None;
    io.movie_seek = false;
    io.movie_repeat = false;
    #[cfg(feature = "runtime")]
    {
        io.movie = None;
    }
}
pub(crate) async fn wait(e: &mut Engine, skippable: bool) -> R<bool> {
    let keys = [Key::Enter, Key::Cancel, Key::Ctrl];
    let mut ready = !e.any_held(&keys);
    while e.io.borrow().movie_playing {
        e.peek().await?;
        if !e.any_held(&keys) {
            ready = true;
        } else if skippable && ready && e.io.borrow().movie_playing {
            stop(e);
            while e.any_held(&keys) {
                e.peek().await?;
            }
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(feature = "runtime")]
pub(crate) fn open(e: &Engine, name: &[u8]) -> R {
    use crysirror_resource::{read_exact_at, subrange};
    let Some(source) = e.files.movie_reader(name) else {
        return e.fault(format!("missing movie {}", e.files.decode(name)));
    };
    let mut header = [0; 8];
    if read_exact_at(source.as_ref(), 0, &mut header).is_err() || &header[..4] != b"VSD1" {
        return e.fault("invalid VSD1 header");
    }
    let start = 8 + u32::from_le_bytes(header[4..].try_into().unwrap()) as u64;
    // Some VSD1 files pad the prologue to a 2048-byte sector.
    let len = source.len().unwrap_or(0);
    let mut buf = [0; 2051];
    let n = len.saturating_sub(start).min(buf.len() as u64) as usize;
    if read_exact_at(source.as_ref(), start, &mut buf[..n]).is_err() {
        return e.fault("truncated VSD1");
    }
    let Some(pad) = buf[..n]
        .windows(4)
        .position(|w| w == [0, 0, 1, 0xba])
        .filter(|&p| buf[..p].iter().all(|&v| v == 0))
    else {
        return e.fault("missing VSD1 program stream");
    };
    let at = start + pad as u64;
    let Ok(stream) = subrange(source, at, len - at) else {
        return e.fault("VSD1 stream range");
    };
    let mut io = e.io.borrow_mut();
    io.movie = Some(stream);
    io.movie_playing = true;
    Ok(())
}
#[cfg(not(feature = "runtime"))]
pub(crate) fn open(e: &Engine, _: &[u8]) -> R {
    e.fault("movie requires the media service")
}
