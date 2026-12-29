// SPDX-License-Identifier: MPL-2.0
//! Read-only local diagnostic. No extraction or game text in reports.
use anyhow::{Context, Result, ensure};
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_luca::{
    CHAPTERS, Harmonia, Language,
    script::{Kind, Record},
};
use crysirror_resource::{ArchiveFormat, DecodeContext, luca_pak::LucaPak, read_exact_at};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{Arc, Mutex},
};

struct Local(Mutex<File>, u64);
impl AssetReader for Local {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.1)
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut file = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("file lock"))?;
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.read(buf))
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}

fn open(root: &Path, path: &Path) -> Result<Arc<dyn AssetReader>> {
    let path = path.canonicalize()?;
    ensure!(
        path.starts_with(root) && path.is_file(),
        "LUCA source outside game directory"
    );
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    Ok(Arc::new(Local(Mutex::new(file), len)))
}

fn inspect_saves(
    dir: &Path,
    game: &Harmonia,
    cx: &DecodeContext,
    available: impl Fn(crysirror_luca::save::StoryAsset) -> bool,
) -> Result<()> {
    use crysirror_luca::save::{StoryPreview, SystemData, THUMBNAIL_LIMIT, check_info};
    use crysirror_resource::read_all;
    let root = dir.canonicalize()?;
    ensure!(root.is_dir(), "LUCA save directory");
    let mut found = false;
    for slot in 0..=254 {
        let path = |ext: &str| root.join(format!("data{slot:03}.{ext}"));
        let info = path("info");
        let data = path("dat");
        let thumb = path("thm");
        if !info.try_exists()? && !data.try_exists()? && (slot == 0 || !thumb.try_exists()?) {
            continue;
        }
        let inspect = || -> Result<()> {
            let info = read_all(open(&root, &info)?.as_ref(), 4096)?;
            let bytes = read_all(open(&root, &data)?.as_ref(), 8 << 20)?;
            if slot == 0 {
                check_info(&info)?;
                let profile = SystemData::parse(game, cx, bytes)?;
                let mut read = 0;
                for chapter in CHAPTERS {
                    let code = game.chapter(chapter, cx)?;
                    let mut pc = 0;
                    while pc < code.len() {
                        let record = Record::at(&code, pc)?;
                        if let Some(point) = record.point
                            && point < 0x4000
                            && profile.is_read(chapter, point)?
                        {
                            read += 1;
                        }
                        pc = record.next;
                    }
                }
                println!(
                    "system read_points={read} end_roll={} cg_flags={}",
                    profile.variable(12001)?,
                    profile
                        .gallery()
                        .mapped_images()
                        .filter(|&id| profile.cg_unlocked(id))
                        .count()
                );
            } else {
                let png = read_all(open(&root, &thumb)?.as_ref(), THUMBNAIL_LIMIT as u64)?;
                let preview = StoryPreview::parse(game, cx, &info, &bytes, &png)?;
                for &asset in &preview.assets {
                    ensure!(available(asset), "LUCA saved resource missing: {asset:?}");
                }
                let state = preview.summary;
                println!(
                    "slot={slot} chapter={} pc={} thumbnail={}x{} rollback={} backlog={} planes={} images={} music={:?} effects={} captions={}",
                    preview.location.chapter,
                    preview.location.pc,
                    preview.thumbnail.width,
                    preview.thumbnail.height,
                    state.rollback,
                    state.backlog,
                    state.planes,
                    state.images,
                    state.music,
                    state.effects,
                    state.captions
                );
            }
            Ok(())
        };
        inspect().with_context(|| format!("LUCA data{slot:03}"))?;
        found = true;
    }
    ensure!(found, "no native LUCA system or story slots");
    Ok(())
}

// Scan the original records without executing commands or dumping strings.
// Keep going after an unmapped opcode. A bad boundary ends only that entry.
fn inspect_dialect(path: &Path, name: &str, entries: &[String]) -> Result<()> {
    use crysirror_luca::profile::Dialect;
    let d = Dialect::named(name)?;
    let path = path.canonicalize()?;
    let cx = DecodeContext::new(ClientId(1));
    let bank = d.open_archive(open(path.parent().context("PAK directory")?, &path)?, &cx)?;
    if entries.is_empty() {
        for row in bank.entries() {
            println!("{} {:?} {} bytes", row.id, row.path, row.size);
        }
        return Ok(());
    }
    let all_seen;
    let entries = if entries == ["--all-seen"] {
        all_seen = bank
            .entries()
            .iter()
            .filter(|row| {
                let path = row.path.as_bytes();
                path.len() == 8
                    && path[..4].eq_ignore_ascii_case(b"SEEN")
                    && path[4..].iter().all(u8::is_ascii_digit)
            })
            .map(|row| row.path.clone())
            .collect::<Vec<_>>();
        ensure!(!all_seen.is_empty(), "archive has no SEENnnnn scripts");
        all_seen.as_slice()
    } else {
        entries
    };
    let tasks = if name.eq_ignore_ascii_case("lb_en") {
        bank.resolve("_task")
            .map(|id| {
                crysirror_resource::read_all(
                    &*bank.open(id, &cx)?,
                    cx.limits.max_entry_size.min(1 << 20),
                )
            })
            .transpose()?
    } else {
        None
    };
    let mut bindings = [0u64; 256];
    let mut counts = [0u64; 256];
    let mut failures = [0u64; 256];
    let mut bad = 0;
    let mut scratch = Vec::new();
    for name in entries {
        let id = bank
            .resolve(name)
            .with_context(|| format!("missing LUCA script {name:?}"))?;
        let bytes = crysirror_resource::read_all(
            &*bank.open(id, &cx)?,
            cx.limits.max_entry_size.min(4 << 20),
        )?;
        let mut pc = 0;
        while pc < bytes.len() {
            let raw = match d.record(&bytes, pc) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("entry {id} PC {pc}: {e:#}");
                    bad += 1;
                    break;
                }
            };
            let i = usize::from(raw.opcode);
            counts[i] += 1;
            match d.decode(&bytes, pc, &mut scratch) {
                Err(e) => {
                    if failures[i] == 0 {
                        eprintln!("entry {id} PC {pc}: {e:#}");
                    }
                    failures[i] += 1;
                }
                Ok(decoded) => {
                    if let Err(e) = d.check_native_binding(&decoded, tasks.as_deref()) {
                        if bindings[i] == 0 {
                            eprintln!("entry {id} PC {pc}: {e:#}");
                        }
                        bindings[i] += 1;
                    }
                }
            }
            pc = raw.next;
        }
    }
    for (i, n) in counts.iter().enumerate().filter(|(_, n)| **n > 0) {
        println!(
            "{i:02X} {} records={n} conversion_errors={} binding_errors={}",
            d.mnemonic(i as u8).unwrap_or("?"),
            failures[i],
            bindings[i]
        );
    }
    println!(
        "scripts={} records={} boundary_errors={bad} conversion_errors={} binding_errors={}",
        entries.len(),
        counts.iter().sum::<u64>(),
        failures.iter().sum::<u64>(),
        bindings.iter().sum::<u64>()
    );
    ensure!(
        bad == 0 && failures.iter().chain(&bindings).all(|n| *n == 0),
        "LUCA script scan found incompatible records"
    );
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("--unmapped") => {
            use crysirror_luca::profile::Dialect;
            for name in Dialect::names() {
                let d = Dialect::named(name)?;
                let missing = d
                    .unmapped()
                    .map(|(op, mnemonic)| format!("{op:02X}={mnemonic}"))
                    .collect::<Vec<_>>();
                println!("{name} {} {}", missing.len(), missing.join(" "));
            }
            return Ok(());
        }
        Some("--dialects") => {
            for name in crysirror_luca::profile::Dialect::names() {
                println!("{name}");
            }
            return Ok(());
        }
        Some("--dialect") => {
            let dialect = args
                .next()
                .and_then(|v| v.into_string().ok())
                .context("expected dialect")?;
            let archive = args.next().context("expected SCRIPT.PAK path")?;
            let entries = args
                .map(|v| {
                    v.into_string()
                        .map_err(|_| anyhow::anyhow!("expected UTF-8 entry name"))
                })
                .collect::<Result<Vec<_>>>()?;
            return inspect_dialect(Path::new(&archive), &dialect, &entries);
        }
        _ => {}
    }
    let dir = std::env::args_os()
        .nth(1)
        .context("supply the Harmonia FHD directory")?;
    let root = Path::new(&dir).canonicalize()?;
    let files = root.join("files");
    let cx = DecodeContext::new(ClientId(1));
    let game = Harmonia::open(
        open(&root, &files.join("SCRIPT.PAK"))?,
        open(&root, &files.join("PARAM.PAK"))?,
        &cx,
    )?;
    let mut save_dirs = Vec::new();
    let mut args = std::env::args_os().skip(2);
    while let Some(arg) = args.next() {
        if arg == "--saves" {
            let dir = args.next().context("--saves needs a directory")?;
            save_dirs.push(dir);
        }
    }
    let (mut packs, mut entries) = (0, 0);
    let mut cz = [0usize; 5];
    let images = std::env::args_os().skip(2).any(|x| x == "--images");
    let audio = std::env::args_os().skip(2).any(|x| x == "--audio");
    let movies = std::env::args_os().skip(2).any(|x| x == "--movies");
    let mut movie_ids = std::collections::BTreeSet::new();
    let mut sources = 0;
    let mut other_cg = None;
    let mut pictures = std::collections::BTreeSet::new();
    let mut music = std::collections::BTreeSet::new();
    let mut effects = std::collections::BTreeSet::new();
    let mut voices = std::collections::BTreeSet::new();
    let mut used = std::collections::BTreeSet::new();
    for sub in [
        "",
        "image",
        "font_win32_1920",
        "fontzc_win32_1920",
        "music",
        "se",
        "voice",
    ] {
        let folder = files.join(sub);
        if !folder.is_dir() {
            continue;
        }
        ensure!(
            folder.canonicalize()?.starts_with(&root),
            "LUCA directory outside root"
        );
        for path in std::fs::read_dir(folder)? {
            let path = path?.path();
            if !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
            {
                continue;
            }
            let archive = LucaPak
                .open(open(&root, &path)?, &cx)
                .with_context(|| format!("LUCA archive {}", path.display()))?;
            for item in archive.entries() {
                match sub {
                    "image" => {
                        pictures.insert(item.id);
                    }
                    "music" => {
                        music.insert(item.id);
                    }
                    "se" => {
                        effects.insert(item.id);
                    }
                    "voice"
                        if path
                            .file_stem()
                            .is_some_and(|s| s.eq_ignore_ascii_case("VOICE")) =>
                    {
                        voices.insert(item.id);
                    }
                    _ => {}
                }
                let source = archive.open(item.id, &cx)?;
                ensure!(
                    archive.resolve(&item.path) == Some(item.id),
                    "LUCA lookup mismatch"
                );
                read_exact_at(source.as_ref(), 0, &mut [0])?;
                read_exact_at(source.as_ref(), item.size - 1, &mut [0])?;
                if images && item.size >= 4 {
                    let mut tag = [0; 4];
                    read_exact_at(source.as_ref(), 0, &mut tag)?;
                    if tag.starts_with(b"CZ") {
                        let data = crysirror_resource::read_all(
                            source.as_ref(),
                            cx.limits.max_entry_size,
                        )?;
                        let image = crysirror_image::luca_cz::CzImage::decode(&data)
                            .with_context(|| format!("CZ resource {sub}/{}", item.id))?;
                        let [width, height] = image.size();
                        if crysirror_image::rgba_len(width, height).is_ok() {
                            image.into_surface()?.validate()?;
                        } else {
                            for y in (0..height).step_by(256) {
                                image
                                    .region([0, y], [width, 256.min(height - y)])?
                                    .validate()?;
                            }
                        }
                        cz[(tag[2] - b'0') as usize] += 1;
                    }
                }
                if movies
                    && sub == "image"
                    && path
                        .file_stem()
                        .is_some_and(|s| s.eq_ignore_ascii_case("BGMOVIE"))
                {
                    ensure!(movie_ids.insert(item.id), "duplicate MVT id {}", item.id);
                    movie(item.id, source.clone())
                        .with_context(|| format!("MVT resource {}", item.id))?;
                }
                if audio
                    && path.file_stem().is_some_and(|stem| {
                        ["VOICE", "SYSVOICE", "SE", "SYSSE", "MUSIC"]
                            .iter()
                            .any(|s| stem.eq_ignore_ascii_case(s))
                    })
                {
                    let mut sound = crysirror_audio::decoder::open_asset(source, Some("ogg"))?;
                    let mut block = [[0.0; 2]; 4096];
                    let mut frames = 0u64;
                    loop {
                        let n = sound.read(&mut block)?;
                        if n == 0 {
                            break;
                        }
                        ensure!(
                            block[..n].iter().flatten().all(|x| x.is_finite()),
                            "invalid PCM"
                        );
                        frames += n as u64;
                        ensure!(
                            frames <= u64::from(sound.sample_rate()) * 3600,
                            "audio duration limit"
                        );
                    }
                    ensure!(frames > 0, "empty audio entry {}", item.id);
                    sources += 1;
                }
                entries += 1;
            }
            if sub == "image"
                && path
                    .file_stem()
                    .is_some_and(|s| s.eq_ignore_ascii_case("OTHCG"))
            {
                ensure!(
                    other_cg.replace(archive).is_none(),
                    "ambiguous LUCA OTHCG archive"
                );
            }
            packs += 1;
        }
    }
    for dir in save_dirs {
        use crysirror_luca::save::StoryAsset;
        inspect_saves(Path::new(&dir), &game, &cx, |asset| match asset {
            StoryAsset::Image(id) => pictures.contains(&u32::from(id)),
            StoryAsset::Voice(id) => voices.contains(&u32::from(id)),
            StoryAsset::Music(id) => music.contains(&id),
            StoryAsset::Effect(id) => effects.contains(&id),
        })?;
    }
    if movies {
        ensure!(
            movie_ids.into_iter().eq(701..=705),
            "missing or unexpected Harmonia FHD movie IDs"
        );
    }
    println!("LUCA System | {packs} archives | {entries} entries");
    if images {
        println!("CZ0..4 {cz:?}");
    }
    println!("{} chapter labels", game.labels(&cx)?.len());
    let gallery = game.gallery(&cx)?;
    println!(
        "{} gallery pages | {} entries | {} mapped images",
        gallery.pages().len(),
        gallery.pages().iter().map(Vec::len).sum::<usize>(),
        gallery.mapped_images().count()
    );
    let show_opcodes = std::env::args_os().skip(2).any(|arg| arg == "--opcodes");
    let mut opcodes = std::collections::BTreeMap::new();
    for id in CHAPTERS {
        let bytes = game.chapter(id, &cx)?;
        let (mut pc, mut count, mut lines, mut logs, mut empty) = (0, 0, 0, 0, 0);
        let mut last = 0;
        while pc < bytes.len() {
            let op = Record::at(&bytes, pc).with_context(|| format!("chapter {id} PC {pc}"))?;
            if show_opcodes {
                let (total, _, chapters, lengths) = opcodes.entry(op.opcode).or_insert_with(|| {
                    (
                        0usize,
                        (id, pc),
                        std::collections::BTreeSet::new(),
                        std::collections::BTreeSet::new(),
                    )
                });
                *total += 1;
                chapters.insert(id);
                lengths.insert(op.operands.len());
            }
            if let Some(line) = op
                .dialogue()
                .with_context(|| format!("chapter {id} PC {pc}"))?
            {
                if line.voice != 0 {
                    used.insert(u32::from(line.voice));
                }
                match line.kind {
                    Kind::Message => lines += 1,
                    Kind::Log(_) => logs += 1,
                }
                if line.text.iter().all(String::is_empty) {
                    empty += 1;
                }
            }
            count += 1;
            last = op.opcode;
            pc = op.next;
        }
        ensure!(last == 0x19, "missing chapter end");
        println!(
            "script {id} | {count} records | {lines} messages | {logs} log entries | {empty} empty"
        );
    }
    if show_opcodes {
        let records: usize = opcodes.values().map(|v| v.0).sum();
        println!(
            "chapter inventory | {records} records | {} distinct opcodes",
            opcodes.len()
        );
        for (opcode, (total, (chapter, pc), chapters, lengths)) in opcodes {
            println!(
                "0x{opcode:02X} | {total} records | {} chapters | {} operand lengths | first chapter {chapter} PC {pc}",
                chapters.len(),
                lengths.len()
            );
        }
    }
    if std::env::args_os().skip(2).any(|arg| arg == "--trace") {
        // This is a control-flow probe. Record and acknowledge external
        // operations without running a renderer, mixer or wall clock.
        use crysirror_luca::media::Media;
        use crysirror_luca::vm::{Operation, Scenario};
        for value in [0, 1] {
            let mut opening = std::collections::BTreeSet::new();
            let mut references = std::collections::BTreeSet::new();
            let mut vm = Scenario::start(&game, &cx)?;
            let mut waits = 0;
            let mut text = 0;
            let mut commands = 0;
            let mut chapters = std::collections::BTreeSet::new();
            while let Some(event) = vm.run(&cx, |id| {
                ensure!(id == 24003, "unexpected system variable {id}");
                Ok(value)
            })? {
                ensure!(
                    commands + text + waits < 100000,
                    "LUCA trace operation limit"
                );
                chapters.insert(event.location.chapter);
                match &event.operation {
                    Operation::Text(_) => text += 1,
                    Operation::Wait(_) => waits += 1,
                    Operation::Media(media) => {
                        commands += 1;
                        let reference = match media {
                            Media::Opening(pair) => {
                                let archive =
                                    other_cg.as_deref().context("missing LUCA OTHCG archive")?;
                                for language in [
                                    Language::Japanese,
                                    Language::English,
                                    Language::SimplifiedChinese,
                                ] {
                                    for image in pair.images(archive, language)? {
                                        opening.insert(image.id);
                                    }
                                }
                                None
                            }
                            Media::Image(image) | Media::Update(image) if image.id >= 65000 => None,
                            Media::Image(image) | Media::Update(image) => {
                                Some(("image", u32::from(image.id), &pictures))
                            }
                            Media::Music { id, .. } => Some(("music", *id, &music)),
                            Media::Effect { id, .. } => Some(("SE", *id, &effects)),
                        };
                        if let Some((bank, id, known)) = reference.filter(|&(_, id, _)| id != 0) {
                            ensure!(
                                known.contains(&id),
                                "missing LUCA {bank} id {id} at {:?}",
                                event.location
                            );
                            references.insert((bank, id));
                        }
                    }
                    Operation::LogEnd { .. } | Operation::Scene(_) | Operation::Native { .. } => {
                        commands += 1
                    }
                }
                vm.complete(event)?;
            }
            ensure!(
                chapters.len() == 9 && vm.location().chapter == 9,
                "incomplete LUCA chapter trace"
            );
            println!(
                "{} distinct image, music and SE references | {} opening images",
                references.len(),
                opening.len()
            );
            println!(
                "dry trace #24003={value} | {} chapters | {text} text | {waits} waits | {commands} external operations",
                chapters.len()
            );
        }
    }
    if audio {
        ensure!(
            used.is_subset(&voices),
            "dialogue references a missing voice"
        );
        println!(
            "{sources} audio sources | {} unique voice references",
            used.len()
        );
    }
    Ok(())
}

fn movie(id: u32, source: Arc<dyn AssetReader>) -> Result<()> {
    use crysirror_io::AssetIo;
    use crysirror_video::webm;
    let demux = webm::Demuxer::new(AssetIo::new(source.clone())?)?;
    let layout = demux.mvt().context("expected MVT video")?;
    let [w, h] = layout.size;
    let mut last = None;
    let mut alpha = [255u8, 0];
    let stats = webm::decode_video_with_metadata(
        AssetIo::new(source)?,
        || false,
        |meta| {
            ensure!(meta.size == layout.size, "MVT frame metadata");
            Ok(())
        },
        |frame| {
            ensure!(
                [frame.width, frame.height] == layout.size
                    && frame.rgba.len() == crysirror_image::rgba_len(w, h)?,
                "MVT frame size"
            );
            ensure!(
                frame.pts_ms >= 0 && last.is_none_or(|t| t < frame.pts_ms),
                "MVT frame time"
            );
            last = Some(frame.pts_ms);
            if layout.side_by_side_alpha() {
                for px in frame.rgba.chunks_exact(4) {
                    alpha[0] = alpha[0].min(px[3]);
                    alpha[1] = alpha[1].max(px[3]);
                }
            }
            Ok(true)
        },
    )?;
    let end = last.context("empty MVT stream")?;
    if let (Some(period), Some(duration)) = (demux.info.frame_ms, demux.info.duration_ms) {
        ensure!(
            (end as f64 + period - duration as f64).abs() <= period,
            "incomplete MVT timeline"
        );
    }
    let matte = if layout.side_by_side_alpha() {
        format!(" | alpha {}..{}", alpha[0], alpha[1])
    } else {
        String::new()
    };
    println!(
        "MVT {id} | {w}x{h} | {} frames | last PTS {end} ms{matte}",
        stats.outputs
    );
    Ok(())
}
