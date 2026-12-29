//! CGMODE dispatches a group with variable 15, a page with 21 and
//! an item with 13. The individual MES pages check the unlock flag again.
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Item {
    group: u32,
    page: u32,
    index: u32,
}

// Match the two tests in the scripts, including their branch targets.
// This keeps the original ordering and gaps without bundling a CG list.
fn collect(code: &[u8], group: u32, flags: &[u8], items: &mut Vec<Item>) {
    let word = |s: &[u8]| u32::from_be_bytes(s[..4].try_into().unwrap());
    let mut section = None;
    for (pc, b) in code.windows(30).enumerate() {
        if b[0] != 0x32 || b[5..7] != [4, 0x32] || b[11] != 0x42 {
            continue;
        }
        let var = word(&b[1..]);
        let value = word(&b[7..]);
        if var == 21 && b[12] == 0x14 {
            let end = word(&b[13..]) as usize;
            section = (value < 3 && end > pc && end <= code.len()).then_some((value, end));
        } else if var == 13
            && value < 4096
            && b[12] == 0x32
            && b[17..26] == [2, 0x32, 0, 0, 0, 1, 0x42, 0x3a, 0x14]
            && let Some((page, end)) = section
            && pc + 30 <= end
            && (pc + 30..=end).contains(&(word(&b[26..]) as usize))
            && flags.get(word(&b[13..]) as usize) == Some(&1)
        {
            items.push(Item {
                group,
                page,
                index: value,
            });
        }
    }
}

// SCMODE selects a replay by group and branch. Approximate its availability
// conservatively using the art flags written by that branch.
fn scenes_in(code: &[u8], group: u32, flags: &[u8], items: &mut Vec<Item>) {
    for (pc, b) in code.windows(17).enumerate() {
        if b[..7] != [0x32, 0, 0, 0, 21, 4, 0x32] || b[11..13] != [0x42, 0x14] {
            continue;
        }
        let page = u32::from_be_bytes(b[7..11].try_into().unwrap());
        let end = u32::from_be_bytes(b[13..17].try_into().unwrap()) as usize;
        let Some(body) = code.get(pc + 17..end) else {
            continue;
        };
        if page > 255 {
            continue;
        }
        let mut seen = group == 0 && page == 0;
        for op in body.windows(11) {
            if op[..6] == [0x32, 0, 0, 0, 1, 0x32] && op[10] == 12 {
                let flag = u32::from_be_bytes(op[6..10].try_into().unwrap()) as usize;
                if (3000..3500).contains(&flag) {
                    seen = flags.get(flag) == Some(&1);
                    if !seen {
                        break;
                    }
                }
            }
        }
        if seen {
            items.push(Item {
                group,
                page,
                index: 0,
            });
        }
    }
}

impl Vm {
    pub(super) async fn gallery(&mut self, e: &mut Engine, scenes: bool) -> R {
        let mut items = vec![];
        for group in 0..if scenes { 12 } else { 14 } {
            let code = Self::gallery_code(e, group, scenes)?;
            if scenes {
                scenes_in(&code, group, &self.banks.flags, &mut items);
            } else {
                collect(&code, group, &self.banks.flags, &mut items);
            }
        }
        if scenes {
            for page in 0..9 {
                if self.banks.flags.get(3500 + page) == Some(&1) {
                    items.push(Item {
                        group: 12,
                        page: page as u32,
                        index: 0,
                    });
                }
            }
        }
        let vars = &self.banks.vars;
        let start = items
            .iter()
            .position(|v| {
                vars[15] == Number(v.group)
                    && vars[21] == Number(v.page)
                    && (scenes || vars[13] == Number(v.index))
            })
            .unwrap_or(0);
        let selected = self
            .browse(e, items.len(), start, |i| {
                let v = items[i];
                if scenes {
                    format!("Scene {:02}   {:02}", v.group + 1, v.page + 1)
                } else {
                    format!(
                        "CG {:02}   {} / {:02}",
                        v.group + 1,
                        v.page + 1,
                        v.index + 1
                    )
                }
                .into_bytes()
            })
            .await?;
        if let Some(i) = selected {
            let item = items[i];
            self.banks.vars[15] = Number(item.group);
            self.banks.vars[21] = Number(item.page);
            if !scenes {
                self.banks.vars[13] = Number(item.index);
            }
        } else {
            self.banks.vars[15] = Number(u32::MAX);
        }
        Ok(())
    }

    pub(super) async fn music_room(&mut self, e: &mut Engine) -> R {
        use crate::files::Kind;
        let tracks: Vec<_> = e
            .files
            .archives(Kind::Music)
            .iter()
            .flat_map(|arc| &arc.index.entries)
            .map(|entry| entry.name.clone())
            .collect();
        if tracks.is_empty() {
            return e.fault("AI6WIN missing music archive");
        }
        e.gfx.cover(None);
        let mut current = None;
        // Keep the archive order. The music channel still owns looping and decode.
        let result = async {
            while let Some(i) = self
                .browse(e, tracks.len(), current.unwrap_or(0), |i| {
                    let mut label = format!(
                        "{}{:02}   ",
                        if current == Some(i) { "> " } else { "  " },
                        i + 1
                    )
                    .into_bytes();
                    label.extend(tracks[i].iter().take(30));
                    label
                })
                .await?
            {
                e.stop_sound(Channel::Music);
                if current == Some(i) {
                    current = None;
                } else {
                    let name = &tracks[i];
                    let Some(sound) = e.files.sound(Kind::Music, name) else {
                        return e.fault(format!("AI6WIN music {}", e.files.decode(name)));
                    };
                    e.play_with_repeat(Channel::Music, sound, e.files.decode(name), true);
                    current = Some(i);
                }
            }
            Ok(())
        }
        .await;
        e.stop_sound(Channel::Music);
        result
    }

    async fn browse(
        &mut self,
        e: &mut Engine,
        len: usize,
        start: usize,
        label: impl Fn(usize) -> Vec<u8>,
    ) -> R<Option<usize>> {
        let mut first = start / 10 * 10;
        loop {
            let mut labels = (first..len.min(first + 10))
                .map(|i| ((i - first) as u32, label(i)))
                .collect::<Vec<_>>();
            if first > 0 {
                labels.push((10, b"Previous page".to_vec()));
            }
            if first + 10 < len {
                labels.push((11, b"Next page".to_vec()));
            }
            labels.push((
                12,
                if len == 0 {
                    b"No unlocked images - Back".to_vec()
                } else {
                    b"Back".to_vec()
                },
            ));
            match self.modal(e, labels).await? {
                11 => first -= 10,
                12 => first += 10,
                0 | 13 => return Ok(None),
                selected => return Ok(Some(first + selected as usize - 1)),
            }
        }
    }
}

pub(super) async fn view(e: &mut Engine) -> R<u32> {
    for key in [Key::Enter, Key::Space, Key::Cancel, Key::Right] {
        e.wait_up(key).await?;
    }
    loop {
        e.peek().await?;
        for (key, result) in [
            (Key::Cancel, 0),
            (Key::Enter, 1),
            (Key::Space, 1),
            (Key::Right, 2),
        ] {
            if e.held(key) {
                e.wait_up(key).await?;
                return Ok(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(bytes: &mut Vec<u8>, var: u8, value: u8, end: u32) {
        bytes.extend([0x32, 0, 0, 0, var, 4, 0x32, 0, 0, 0, value, 0x42, 0x14]);
        bytes.extend(end.to_be_bytes());
    }

    #[test]
    fn gallery_preserves_item_indices_and_checks_the_flag_and_branch_bounds() {
        let mut bytes = vec![];
        branch(&mut bytes, 21, 2, 48);
        bytes.extend([
            0x32, 0, 0, 0, 13, 4, 0x32, 0, 0, 0, 8, 0x42, 0x32, 0, 0, 0x0b, 0xb8, 2, 0x32, 0, 0, 0,
            1, 0x42, 0x3a, 0x14,
        ]);
        bytes.extend(48u32.to_be_bytes());
        bytes.push(0);
        let mut items = vec![];
        let mut flags = vec![0; 4096];
        collect(&bytes, 3, &flags, &mut items);
        flags[3000] = 1;
        collect(&bytes[..47], 3, &flags, &mut items);
        assert!(items.is_empty());
        collect(&bytes, 3, &flags, &mut items);
        assert_eq!(
            items,
            [Item {
                group: 3,
                page: 2,
                index: 8
            }]
        );
    }

    #[test]
    fn replay_requires_all_referenced_images() {
        let mut bytes = vec![];
        branch(&mut bytes, 21, 7, 39);
        for flag in [3001u32, 3002] {
            bytes.extend([0x32, 0, 0, 0, 1, 0x32]);
            bytes.extend(flag.to_be_bytes());
            bytes.push(12);
        }
        let mut items = vec![];
        let mut flags = vec![0; 4096];
        flags[3001] = 1;
        scenes_in(&bytes, 2, &flags, &mut items);
        assert!(items.is_empty());
        flags[3002] = 1;
        scenes_in(&bytes, 2, &flags, &mut items);
        assert_eq!(
            items,
            [Item {
                group: 2,
                page: 7,
                index: 0
            }]
        );
    }
}
