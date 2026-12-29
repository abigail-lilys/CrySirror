//! Exercise the same Flow and checkpoint verifier as play. No PC, variable or
//! label is assigned by the test driver. Only legal host answers are supplied.
use super::*;
use std::path::PathBuf;
fn installed() -> Result<Scripts> {
    let root = PathBuf::from(std::env::var("FUYUKURU_SCRIPTS")?);
    let vo = PathBuf::from(std::env::var("FUYUKURU_VO")?);
    let mut scripts = Scripts::load(|n| Ok(std::fs::read(root.join(n))?))?;
    scripts.bind_tracks(|p| Ok(std::fs::read(vo.join(p.rsplit('/').next().unwrap()))?))?;
    Ok(scripts)
}

fn verify(f: &Flow, s: &Scripts) -> Result<()> {
    let rec = Receipt::capture(f)?;
    let bytes = serde_json::to_vec(&rec)?;
    let loaded = serde_json::from_slice::<Receipt>(&bytes)?.restore(s)?;
    assert_eq!(serde_json::to_vec(&loaded)?, serde_json::to_vec(f)?);
    let mut bad: Value = serde_json::from_slice(&bytes)?;
    bad["route"]["inputs"] = json!([if f.history == [1] { 2 } else { 1 }]);
    assert!(serde_json::from_value::<Receipt>(bad)?.restore(s).is_err());
    Ok(())
}
#[test]
#[ignore = "requires external checked Fuyukuru script and VO corpus"]
fn installed_branch_waits_and_cold_restore() -> Result<()> {
    let s = installed()?;
    for movie in [None, Some(1), Some(0)] {
        for branch in [1, 2] {
            let mut f = Flow::new(781, movie.is_some());
            let mut order = Vec::<String>::new();
            let mut voiced = 0;
            let mut op = false;
            let mut run = false;
            let mut waits = 0;
            let mut ended = false;
            let mut returned = false;
            let mut prompt = None;
            let mut final_waits = Vec::new();
            for _ in 0..65000 {
                use Command::*;
                let event = f
                    .drive(&s)
                    .with_context(|| format!("{} {:?} page {}", f.module, f.vm.label, f.pages))?;
                let first = order.last() != Some(&f.module);
                if first {
                    order.push(f.module.clone());
                }
                let reply = match event {
                    Title if f.pages == 0 => Some(1),
                    Title => {
                        assert_eq!(branch, 2);
                        assert_eq!(f.module, "MAIN.MES");
                        assert_eq!(f.pages, 2533);
                        ended = true;
                        break;
                    }
                    Boundary => {
                        assert_eq!(branch, 1);
                        assert_eq!(f.module, "FK005.MES");
                        assert_eq!(f.pages, 2597);
                        ended = true;
                        break;
                    }
                    Message => {
                        if f.pages == 135 {
                            assert_eq!(f.module, "FK002.MES");
                            assert!(!f.white);
                        }
                        if f.pages == 316 {
                            assert_eq!(f.module, "FK003.MES");
                        }
                        if f.pages == 1509 {
                            assert_eq!(f.module, "FK004.MES");
                        }
                        if f.pages == 2309 {
                            assert_eq!((f.module.as_str(), f.vm.label), ("FK004.MES", Some(802)));
                            assert!(!f.speaker.is_empty() && !f.text.is_empty());
                            prompt = Some((f.speaker.clone(), f.text.clone()));
                        }
                        if f.module == "FK005.MES" {
                            final_waits.push((f.pages, f.vm.label));
                        }
                        if f.pages == 2310 {
                            assert!(returned);
                            assert_eq!(
                                f.module,
                                if branch == 1 {
                                    "FK004A.MES"
                                } else {
                                    "FK004B.MES"
                                }
                            );
                        }
                        if f.module == "FK003.MES" && f.track.is_some() {
                            assert!(f.voice.is_some());
                            voiced += 1;
                            if f.vm.label == Some(283) {
                                f.tick_track(&s.tracks, 5999, false)?;
                                assert_eq!(f.track.as_ref().unwrap().applied, [false]);
                                let before = f.planes[&0].clone();
                                verify(&f, &s)?;
                                f.tick_track(&s.tracks, 6000, false)?;
                                assert_eq!(f.track.as_ref().unwrap().applied, [true]);
                                assert_eq!((before.scale, f.planes[&0].scale), (50, 50));
                                assert_ne!(before.body, f.planes[&0].body);
                                assert_ne!(before.face, f.planes[&0].face);
                                verify(&f, &s)?;
                            }
                        }
                        if matches!(
                            f.pages,
                            134..=135 | 315..=316 | 1508..=1509 | 2309..=2310 | 2499..=2500 | 2533 | 2596..=2597
                        ) || (f.module == "FK004A.MES" && f.vm.label == Some(260))
                        {
                            verify(&f, &s)?;
                        }
                        f.turn(&s)?;
                        continue;
                    }
                    Choice => {
                        assert_eq!((f.pages, f.vm.label), (2309, Some(803)));
                        assert_eq!(f.choices.iter().map(|t| t.0).collect::<Vec<_>>(), [1, 2]);
                        let (speaker, text) = prompt.take().context("missing previous line")?;
                        assert_eq!(f.speaker, speaker);
                        assert_eq!(f.text, text);
                        let waiting = Receipt::capture(&f)?;
                        assert!(f.select(0).is_err());
                        assert_eq!(Receipt::capture(&f)?, waiting);
                        for key in ["seed", "digest"] {
                            let mut bad = serde_json::to_value(&waiting)?;
                            let item = if key == "seed" {
                                &mut bad[key]
                            } else {
                                &mut bad[key][0]
                            };
                            *item = json!(item.as_u64().unwrap() ^ 1);
                            assert!(serde_json::from_value::<Receipt>(bad)?.restore(&s).is_err());
                        }
                        verify(&f, &s)?;
                        f.select(branch)?;
                        waits += 1;
                        continue;
                    }
                    Open(path) => {
                        op |= path.ends_with("/OP.VSD");
                        None
                    }
                    Loop(path) => {
                        assert!(path.ends_with("/RUN00.VSD"));
                        run = true;
                        None
                    }
                    Movie => {
                        f.movie_result(movie.context("unexpected movie")?)?;
                        continue;
                    }
                    Poll(_) | EffectBusy(_) | MusicBusy => Some(0),
                    Spin(_, reveal) => {
                        f.white = !reveal;
                        None
                    }
                    Cover { reveal, .. } => {
                        f.covered = !reveal;
                        None
                    }
                    Join(_) => {
                        f.finish_join()?;
                        None
                    }
                    Blend(_) => {
                        f.previous = None;
                        None
                    }
                    Surface(..) => {
                        f.finish_surface()?;
                        None
                    }
                    Frame if !f.history.is_empty() && !returned => {
                        assert_eq!(f.vm.pc, 0x58c);
                        assert_eq!(f.vm.vars.global_int(18)?, branch);
                        returned = true;
                        None
                    }
                    Frame | Delay(_) | Music(_) | Fade(..) | StopAux(..) | Effect(..) | Close
                    | Impact | Slash(_) | Flash(..) => None,
                };
                f.reply(reply)?;
            }
            assert!(ended);
            assert_eq!((voiced, waits), (9, 1));
            assert_eq!(f.history, [branch]);
            assert!(prompt.is_none());
            if branch == 1 {
                assert_eq!(final_waits, [(2596, Some(0)), (2597, Some(1))]);
            } else {
                assert!(final_waits.is_empty());
            }
            assert_eq!(op, movie.is_some());
            assert_eq!(run, movie.is_some() && branch == 1);
            assert_eq!(f.results, movie.map_or_else(Vec::new, |v| vec![v; 3]));
            assert!(f.looping.is_none());
            assert_eq!(
                &order[..6],
                [
                    "START.MES",
                    "MAIN.MES",
                    "FK001.MES",
                    "FK002.MES",
                    "FK003.MES",
                    "FK004.MES"
                ]
            );
            assert_eq!(
                &order[6..],
                if branch == 1 {
                    &["FK004A.MES", "FK005.MES"][..]
                } else {
                    &["FK004B.MES", "FK004C.MES", "MAIN.MES"][..]
                }
            );
        }
    }
    Ok(())
}
