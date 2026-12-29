// SPDX-License-Identifier: MPL-2.0
//! A standalone SWF movie, played by the Ruffle player the BGI runtime
//! embeds (`crysirror_flash`). An explicitly selected
//! `.swf` is always the entry; a folder no other engine claims plays its
//! largest movie.
use super::*;
use crate::source_path::SourceFile;
use std::io::Read;

fn is_movie(dir: &SourcePath, name: &str) -> Result<bool> {
    let mut signature = [0; 3];
    Ok(SourceFile::open(dir.join(name))?.read_exact(&mut signature).is_ok()
        && matches!(&signature, b"FWS" | b"CWS" | b"ZWS"))
}

pub(super) fn plan(dir: &SourcePath, movie: &str, name: &str) -> Result<Plan> {
    ensure!(!movie.contains(['/', '\\', ':', '\0']), "invalid SWF name");
    ensure!(is_movie(dir, movie)?, "{movie} is not an SWF movie");
    let title = Path::new(movie).file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    // The adapter requests the movie's stage size once Ruffle has parsed it.
    Ok(Plan {
        engine: "Flash",
        project: project(title, [800, 600], "flash", json!({"movie": movie})),
        profiles: Default::default(),
        mounts: Vec::new(),
        evidence: Vec::new(),
    })
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let mut movies = Vec::new();
    for movie in with_ext(names, "swf") {
        if is_movie(dir, movie)? {
            movies.push((dir.join(movie).metadata().map(|m| m.len()).unwrap_or(0), movie));
        }
    }
    let Some((_, movie)) = movies.into_iter().max() else { return Ok(None) };
    plan(dir, movie, name).map(Some)
}
