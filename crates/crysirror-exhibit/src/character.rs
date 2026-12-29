// SPDX-License-Identifier: MPL-2.0
//! Scoped character definitions and v1 unpositioned character-voice policy.
use crate::{
    branch::number,
    character_body,
    registers::{Registers, Value},
};
use anyhow::{Context, Result, ensure};
use crysirror_resource::text_stream::decode_shift_jis;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Profile {
    V1,
    Midori2011,
}

#[derive(Debug, PartialEq)]
pub(super) struct Definition {
    id: u8,
    variants: u8,
    voice_enabled: bool,
    expression: Vec<u8>,
    // Four names, three call-me forms and three call-you forms (0x265b0).
    forms: [Vec<u8>; 10],
    reg_base: i32,
    reg_span: u8,
    profile: Profile,
}

impl Definition {
    pub fn parse(raw: &[u8]) -> Result<Self> {
        Self::parse_profile(raw, Profile::V1, false)
    }

    pub fn parse_2011(raw: &[u8]) -> Result<Self> {
        Self::parse_profile(raw, Profile::Midori2011, false)
    }

    /// The late cmdCreateCharacter keeps the 2011 semantics; its table
    /// size comes from the resident (RetouchCharacterManager::create) and
    /// variant tables are sized by the record, so the 2011 caps do not apply.
    pub fn parse_late(raw: &[u8]) -> Result<Self> {
        Self::parse_profile(raw, Profile::Midori2011, true)
    }

    fn parse_profile(raw: &[u8], profile: Profile, late: bool) -> Result<Self> {
        ensure!(raw.len() <= 2048, "oversized ExHibit character definition");
        let fields: Vec<_> = raw.splitn(15, |&b| b == b',').collect();
        ensure!(
            fields.len() == 14,
            "unsupported ExHibit character definition layout"
        );
        let id = u8::try_from(number(fields[0])?)?;
        let variants = u8::try_from(number(fields[1])?)?;
        let voice_enabled = match number(fields[2])? {
            0 => false,
            1 => true,
            _ => anyhow::bail!("unsupported ExHibit character voice field"),
        };
        let (max_id, max_variants, base, span) = match profile {
            Profile::V1 => (34, 26, 100, 8),
            Profile::Midori2011 if late => (u8::MAX, u8::MAX, 200, 4),
            Profile::Midori2011 => (36, 36, 200, 4),
        };
        ensure!(
            (3..=max_id).contains(&id) && variants <= max_variants,
            "unsupported ExHibit ordinary character range"
        );
        for &field in &fields[3..] {
            let text = decode_shift_jis(field, 128).context("ExHibit character field encoding")?;
            ensure!(
                !text.chars().any(char::is_control),
                "unsupported control in ExHibit character definition"
            );
        }
        Ok(Self {
            id,
            variants,
            voice_enabled,
            expression: fields[3].to_vec(),
            forms: std::array::from_fn(|i| fields[4 + i].to_vec()),
            // setReg stores [base,len] as descriptor metadata; it does not clear R.
            reg_base: base + i32::from(span) * i32::from(id),
            reg_span: span,
            profile,
        })
    }
}

pub(super) struct Catalog {
    capacity: usize,
    definitions: BTreeMap<u8, Definition>,
    bodies: BTreeMap<(u8, u8), character_body::Definition>,
    bodies_2011: BTreeMap<(u8, u8), character_body::Definition2011>,
    /// action242 (late 0x136c00): face animation programs keyed by
    /// (character, body, face, channel) for the faces defined at the call.
    face_sequences: BTreeMap<(u8, u8, usize, i32), Vec<u8>>,
}
impl Catalog {
    pub(super) fn read_v1_voice_definitions(
        storage: &dyn crysirror_core::service::ClientStorage,
        capacity: usize,
    ) -> Result<Self> {
        let path = crate::script_path("defChara")?;
        let reader = storage.open_read(&path)?;
        let script =
            crate::Script::new(crysirror_resource::read_all(reader.as_ref(), 8 << 20)?, 1)?;
        let mut catalog = Self::new(capacity);
        let mut pc = script.pc;
        for _ in 0..script.remaining {
            let (header, raw, end) = crate::branch::envelope(&script.bytes, pc)?;
            if header == 0x0100_0030 {
                catalog.define(Definition::parse(
                    raw.context("missing character definition")?,
                )?)?;
            } else if header == 0x0100_0031 {
                catalog.define_body(character_body::Definition::parse(
                    raw.context("missing body definition")?,
                )?)?;
            }
            pc = end;
        }
        ensure!(
            pc == script.bytes.len(),
            "invalid ExHibit character-definition extent"
        );
        Ok(catalog)
    }

    /// The display name a definition carries (its first text field).
    pub(super) fn name(&self, id: u8) -> Option<&[u8]> {
        self.definitions.get(&id).map(|d| d.expression.as_slice()).filter(|n| !n.is_empty())
    }
    pub(super) fn has_definition(&self, id: u8) -> bool {
        self.definitions.contains_key(&id)
    }
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            definitions: BTreeMap::new(),
            bodies: BTreeMap::new(),
            bodies_2011: BTreeMap::new(),
            face_sequences: BTreeMap::new(),
        }
    }

    pub fn define(&mut self, definition: Definition) -> Result<()> {
        let id = definition.id;
        ensure!(
            usize::from(id) < self.capacity && !self.definitions.contains_key(&id),
            "unsupported ExHibit duplicate or out-of-range character {id}"
        );
        self.definitions.insert(id, definition);
        Ok(())
    }

    pub fn define_body(&mut self, definition: character_body::Definition) -> Result<()> {
        let key = (definition.character, definition.variant);
        let actor = self
            .definitions
            .get(&key.0)
            .context("undefined ExHibit body character")?;
        ensure!(
            actor.profile == Profile::V1
                && key.1 < actor.variants
                && !self.bodies.contains_key(&key),
            "unsupported ExHibit duplicate or out-of-range body variant"
        );
        self.bodies.insert(key, definition);
        Ok(())
    }

    pub fn define_body_2011(&mut self, definition: character_body::Definition2011) -> Result<()> {
        let key = (definition.character, definition.variant);
        let actor = self
            .definitions
            .get(&key.0)
            .context("undefined ExHibit 2011 body character")?;
        ensure!(
            actor.profile == Profile::Midori2011
                && key.1 < actor.variants
                && !self.bodies_2011.contains_key(&key),
            "unsupported ExHibit 2011 duplicate or out-of-range body variant"
        );
        self.bodies_2011.insert(key, definition);
        Ok(())
    }

    pub fn body(&self, actor: u8, variant: u8) -> Option<&character_body::Definition> {
        self.bodies.get(&(actor, variant))
    }

    /// setFaceAnimationSeq: body/face -1 select every allocated body or
    /// face; only channels 0 and 1 are stored by the native face slots.
    pub fn set_face_sequence(&mut self, actor: u8, body: i32, face: i32, channel: i32, program: &[u8]) -> Result<()> {
        let variants = self.definitions.get(&actor).map_or(0, |d| d.variants);
        if !matches!(channel, 0 | 1) {
            return Ok(());
        }
        let bodies: Vec<u8> = if body == -1 {
            (0..variants).collect()
        } else {
            u8::try_from(body).ok().filter(|b| *b < variants).into_iter().collect()
        };
        for body in bodies {
            let Some(faces) = self.bodies_2011.get(&(actor, body)).map(|d| d.face_count()) else { continue };
            let selected: Vec<usize> = if face == -1 {
                (0..faces).collect()
            } else {
                usize::try_from(face).ok().filter(|f| *f < faces).into_iter().collect()
            };
            for f in selected {
                self.face_sequences.insert((actor, body, f, channel), program.to_vec());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn face_sequence(&self, actor: u8, body: u8, face: usize, channel: i32) -> Option<&[u8]> {
        self.face_sequences.get(&(actor, body, face, channel)).map(Vec::as_slice)
    }

    pub fn body_2011(&self, actor: u8, variant: u8) -> Option<&character_body::Definition2011> {
        self.bodies_2011.get(&(actor, variant))
    }

    pub fn body_count(&self) -> usize {
        self.bodies.len() + self.bodies_2011.len()
    }

    pub fn len(&self) -> usize {
        self.definitions.len()
    }

    /// The 0x288a0 unpositioned, non-skip path only. The character has not
    /// entered a scene or acquired pan, lip-sync or loop-ducking state.
    /// The 2011/late say voice volume before the device level table:
    /// isPlayableVoice (definition voice byte, isMuteVoice) and
    /// correctVoiceVolume (2011 0x58aa0, late 0xc0630). Character ids index
    /// the per-character S43/S44 pairs while S30 bit 0 selects them;
    /// otherwise S30 bit 19 mutes and packed S34 scales. The late resident
    /// also applies the voice master volume in S9 (get_voice_master_volume
    /// stores 0x8100 when the register holds no master yet). The
    /// positional correction of entered characters (correctVoice) is not
    /// applied.
    pub fn voice_levels_2011(&self, id: u8, regs: &mut Registers, late: bool) -> Result<Option<[i32; 2]>> {
        let Some(actor) = self.definitions.get(&id) else { return Ok(None) };
        ensure!(actor.profile == Profile::Midori2011, "unsupported ExHibit v1 character in a 2011 say");
        if !actor.voice_enabled {
            return Ok(None);
        }
        let s30 = regs.read(Value::System(30))?;
        let indexed = (id as usize) < self.capacity;
        if s30 & 1 == 0 {
            if s30 & 0x8_0000 != 0 {
                return Ok(None);
            }
            let packed = regs.read(Value::System(34))? as u32;
            return Ok(Some([(packed >> 16) as i32, (packed & 0xffff) as i32]));
        }
        if indexed && regs.read(Value::System(43 + 2 * i32::from(id)))? != 0 {
            return Ok(None);
        }
        let volume = if indexed { regs.read(Value::System(44 + 2 * i32::from(id)))? } else { 256 };
        let master = if late {
            let s9 = regs.read(Value::System(9))? as i16;
            if s9 < 0 {
                i32::from(s9) & 0x1ff
            } else {
                regs.set_system(9, 0x8100)?;
                256
            }
        } else {
            256
        };
        let level = if late { volume * master * 256 / 0x10000 } else { volume * 256 / 256 };
        Ok(Some([level; 2]))
    }

    pub fn unpositioned_voice_gain(&self, id: u8, regs: &Registers) -> Result<Option<[u32; 2]>> {
        // sc00 reserves the first three unvoiced characters before def.rld.
        if id < 3 && !self.has_definition(id) {
            return Ok(None);
        }
        let actor = self
            .definitions
            .get(&id)
            .context("undefined ExHibit voice character")?;
        ensure!(
            actor.profile == Profile::V1,
            "unsupported ExHibit 2011 character voice profile"
        );
        if !actor.voice_enabled {
            return Ok(None);
        }
        let s = |i| regs.read(Value::System(i));
        let gain = if s(30)? != 0 {
            let mute = 43 + 2 * i32::from(id);
            if s(mute)? != 0 {
                return Ok(None);
            }
            [s(mute + 1)?; 2]
        } else {
            if s(40)? != 0 {
                return Ok(None);
            }
            [s(41)?, s(42)?]
        };
        ensure!(
            gain.iter().all(|v| (0..=256).contains(v)),
            "unsupported ExHibit character voice gain"
        );
        // Native multiplies the unpositioned unity 256 by each Q8 register
        // and then divides by 256. Zero gain is distinct from the mute bit.
        Ok(Some(gain.map(|n| n as u32)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn definition(id: u8, voice: bool) -> Result<Definition> {
        let mut fields = vec![
            id.to_string().into_bytes(),
            b"24".to_vec(),
            u8::from(voice).to_string().into_bytes(),
            vec![0x93, 0xfa],
            b"Example".to_vec(),
        ];
        fields.resize(14, vec![]);
        Definition::parse(&fields.join(&b','))
    }

    #[test]
    fn authored_voice_and_system_modes_are_independent_of_effect_gain() -> Result<()> {
        let mut chars = Catalog::new(37);
        let character = definition(5, true)?;
        assert_eq!(character.variants, 24);
        assert_eq!(character.reg_base, 140);
        assert_eq!(character.expression, [0x93, 0xfa]);
        assert_eq!(character.forms[0], b"Example");
        chars.define(character)?;
        chars.define(definition(6, false)?)?;
        assert!(chars.define(definition(5, false)?).is_err());
        assert!(Catalog::new(5).define(definition(5, true)?).is_err());
        let mut r = crate::native_state_tests::fresh(1)?;
        r.set_system(38, 11)?;
        assert_eq!(chars.unpositioned_voice_gain(5, &r)?, Some([128, 128]));
        assert_eq!(chars.unpositioned_voice_gain(6, &r)?, None);
        assert!(chars.unpositioned_voice_gain(7, &r).is_err());
        r.set_system(54, 0)?;
        assert_eq!(chars.unpositioned_voice_gain(5, &r)?, Some([0, 0]));
        r.set_system(53, 1)?;
        assert_eq!(chars.unpositioned_voice_gain(5, &r)?, None);
        r.set_system(30, 0)?;
        r.set_system(41, 64)?;
        r.set_system(42, 224)?;
        assert_eq!(chars.unpositioned_voice_gain(5, &r)?, Some([64, 224]));
        r.set_system(42, -1)?;
        assert!(chars.unpositioned_voice_gain(5, &r).is_err());
        r.set_system(40, 1)?;
        assert_eq!(chars.unpositioned_voice_gain(5, &r)?, None);
        Ok(())
    }

    #[test]
    fn body_install_requires_its_actor_and_variant_slot_without_touching_voice() -> Result<()> {
        let parse =
            |id, body| character_body::Definition::parse(&character_body::tests::payload(id, body));
        let mut chars = Catalog::new(37);
        assert!(chars.define_body(parse(5, 11)?).is_err());
        chars.define(definition(5, true)?)?;
        assert!(chars.define_body(parse(5, 24)?).is_err());
        chars.define_body(parse(5, 11)?)?;
        assert!(chars.define_body(parse(5, 11)?).is_err());
        assert_eq!(chars.body_count(), 1);
        assert_eq!(
            chars.unpositioned_voice_gain(5, &crate::native_state_tests::fresh(1)?)?,
            Some([128, 128])
        );
        Ok(())
    }

    #[test]
    fn midori_authored_definition_and_body_dispatch_have_distinct_register_ownership() -> Result<()>
    {
        use crate::{Action, Script};
        let mut data = b"\0DLR".to_vec();
        for n in [3u32, 12, 3] {
            data.extend(n.to_le_bytes());
        }
        data.extend([0x30, 0, 0, 1]);
        let mut args = vec![b"9".as_slice(), b"36", b"1", b"example", b"Test"];
        args.resize(14, b"");
        data.extend(args.join(&b','));
        data.push(0);
        for variant in [26, 35] {
            data.extend([0x31, 0, 0, 0x11]);
            data.extend(character_body::tests::payload_2011(9, variant));
            data.push(0);
        }
        let mut script = Script::new(data, 3)?;
        let Action::DefineCharacter(actor) = script.next()? else {
            anyhow::bail!("expected Midori actor definition");
        };
        assert_eq!(
            (actor.reg_base, actor.reg_span, actor.variants),
            (236, 4, 36)
        );
        assert_eq!(actor.profile, Profile::Midori2011);
        assert!(Definition::parse(&args.join(&b',')).is_err());
        let mut actors = Catalog::new(37);
        actors.define(actor)?;
        for i in 0..2 {
            let Action::DefineBody2011(body) = script.next()? else {
                anyhow::bail!("expected Midori body definition");
            };
            assert_eq!(body.variant, [26, 35][i]);
            actors.define_body_2011(body)?;
        }
        assert_eq!(actors.body_count(), 2);
        let duplicate =
            character_body::Definition2011::parse(&character_body::tests::payload_2011(9, 26))?;
        assert!(actors.define_body_2011(duplicate).is_err());
        let v1 = character_body::Definition::parse(&character_body::tests::payload(9, 10))?;
        assert!(actors.define_body(v1).is_err());
        assert!(
            actors
                .unpositioned_voice_gain(9, &crate::native_state_tests::fresh(3)?)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn unexpected_schema_range_and_code_page_are_rejected() {
        assert!(Definition::parse(b"5,24,1").is_err());
        assert!(Definition::parse(b"5,24,2,k,,,,,,,,,,").is_err());
        assert!(Definition::parse(b"5,27,1,k,,,,,,,,,,").is_err());
        assert!(Definition::parse(b"35,24,1,k,,,,,,,,,,").is_err());
        assert!(Definition::parse(b"5,24,1,\x82,,,,,,,,,,").is_err());
    }
}
