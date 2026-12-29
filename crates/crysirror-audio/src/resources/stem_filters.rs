// SPDX-License-Identifier: MPL-2.0
//! Prepare each selected stereo pair on the worker. Keeping stems separate
//! preserves gain ramps, seeks and masks when a voice is reopened.
use super::*;
use crysirror_core::service::{PcmAudio, WaveFilter};

pub(super) fn prepare(
    source: &mut dyn AudioSource,
    chain: &[WaveFilter],
    budget: &Arc<AtomicUsize>,
    cancel: &Cancellation,
) -> Result<PcmAudio> {
    let mut samples = Vec::new();
    let mut block = vec![[0.; 2]; 4096];
    loop {
        cancel.check()?;
        let n = source.read(&mut block)?;
        if n == 0 {
            break;
        }
        ensure!(
            n <= block.len() && samples.len() / 2 + n <= crate::voice_compression::MAX_INPUT_FRAMES,
            "multi-track filter input budget"
        );
        samples.extend_from_slice(block[..n].as_flattened());
    }
    let rate = source.sample_rate();
    let (ch, pcm) = crate::wave_filters::apply(chain, rate, 2, samples, cancel)?;
    let count = pcm.len() / ch as usize;
    let mut charge = Charge::new(budget.clone(), count * 16)?;
    let frames = pcm
        .chunks_exact(ch as usize)
        .map(|row| [row[0], row[ch as usize - 1]])
        .collect();
    let mut out = PcmAudio::new(rate, frames)?;
    charge.shrink(count * 8);
    out.retain_storage(Arc::new(charge));
    Ok(out)
}
