// SPDX-License-Identifier: MPL-2.0
//! Early beta-2 containers. Kaketsuki trial 0.220 registers the command and
//! attribute ordinals at 0x43215c. The later SDK reorders both tables.
//! The 0.224/225 changes follow the publisher's beta-2 release history.
use super::*;

#[rustfmt::skip]
const COMMANDS: &[(&str, &[&str])] = &[
    ("CG", &["ID", "NO", "E", "A", "X", "Y", "SX", "SY", "Z", "FILE", "MID", "MNO", "ME", "MX", "MY", "MFILE", "MLINK", "T", "TID", "TNO", "TA", "MODE", "FRAME"]),
    ("CGACT", &["ID", "NO", "ID2", "NO2", "Z2", "SET", "SETSTR", "X", "Y", "X2", "Y2", "SX", "SY", "SIZE", "SIZE2", "ROTATION", "SAIDO", "MEIDO", "AKARUSA", "MONO", "VERTICAL", "HORIZONTAL", "MOSAIC", "BLUR", "DIFFUSION", "REVERSE", "RECTPAINT", "TEXT", "COPY", "COPY2", "SWAP", "SWAP2"]),
    ("CGEND", &["ID", "NO"]),
    ("CGINFO", &["ID", "NO", "EXIST", "E", "A", "X", "Y", "Z", "MID", "ME", "MX", "MY", "MFILE", "MLINK", "T", "TID", "TA", "MODE", "FRAME", "TOTALFRAME", "SX", "SY", "GIFLOOP", "GIFWAIT", "ONMOUSE", "COLOR", "LET", "SET", "SET2"]),
    ("CLIPACT", &["TEXT", "SET"]),
    ("CLIPINFO", &["TEXT", "LET"]),
    ("DIALOG", &["CAPTION", "STR", "STR2", "STR3", "STR4", "STR5", "STR6", "STR7", "STR8", "DEFSTR", "LETSTR", "LET", "OK", "OKCANCEL", "YESNO", "YESNOCANCEL", "INPUT", "DEFBUTTON", "FILEOPEN", "FILEEXT", "FOLDER", "CHECKBOX", "SLIDER", "A", "A2", "A3", "A4", "A5", "A6", "A7", "A8", "E", "E2", "E3", "E4", "E5", "E6", "E7", "E8", "CHECK", "CHECK2", "CHECK3", "CHECK4", "CHECK5", "CHECK6", "CHECK7", "CHECK8", "NOWAIT"]),
    ("ELSE", &[]),
    ("END", &[]),
    ("ERROR", &["NO", "SET", "COM_CG", "COM_CGACT", "COM_CGEND", "COM_CGINFO", "COM_CLIPACT", "COM_CLIPINFO", "COM_DIALOG", "COM_ELSE", "COM_END", "COM_ERROR", "COM_ERRORINFO", "COM_FILEINFO", "COM_FILEEXEC", "COM_FLT", "COM_FONT", "COM_FONTINFO", "COM_FPS", "COM_G_FLT", "COM_G_INT", "COM_G_STR", "COM_G_VAR", "COM_GO", "COM_GOSUB", "COM_IF", "COM_IFBLEND", "COM_IFBREAK", "COM_IFCONTINUE", "COM_IFEND", "COM_INT", "COM_INPUT", "COM_LABEL", "COM_LABELINFO", "COM_LET", "COM_LOAD", "COM_LOOP", "COM_LOOPBREAK", "COM_LOOPCONTINUE", "COM_LOOPEND", "COM_MACRO", "COM_MATH", "COM_MENU", "COM_MENUEND", "COM_MENUINFO", "COM_MOUSE", "COM_MOVIE", "COM_MOVIEEND", "COM_MOVIEINFO", "COM_REGINFO", "COM_RETURN", "COM_RETURNBREAK", "COM_RETURNCODE", "COM_S_FLT", "COM_S_INT", "COM_S_STR", "COM_S_VAR", "COM_SAVE", "COM_SOUND", "COM_SOUNDEND", "COM_SOUNDINFO", "COM_STR", "COM_SYSTEM", "COM_TASK", "COM_TASKEND", "COM_TASKINFO", "COM_TEXT", "COM_TEXTINFO", "COM_VAR", "COM_VARACT", "COM_VARINFO", "COM_VWORD", "COM_WAIT", "COM_WINDOW", "COM_WINDOWEND", "COM_WINDOWINFO", "COM_WORD", "COM_PRODUCT"]),
    ("ERRORINFO", &["NO", "LET"]),
    ("FILEINFO", &["FOLDER", "FILE", "CGFILE", "SOUNDFILE", "EXIST", "SIZE", "RELATION", "LET"]),
    ("FILEEXEC", &["FILE", "PARAM"]),
    ("FLT", &[]),
    ("FONT", &["NO", "NAME", "ANTIALIASING", "COLOR", "SIZE"]),
    ("FONTINFO", &["NO", "NAME", "ANTIALIASING", "COLOR", "SIZE", "NUM", "PITCH", "X", "Y", "SX", "SY", "SET", "SETSTR", "LET"]),
    ("FPS", &["SET", "SKIP"]),
    ("G_FLT", &[]),
    ("G_INT", &[]),
    ("G_STR", &[]),
    ("G_VAR", &[]),
    ("GO", &["#"]),
    ("GOSUB", &["#", "PINT", "PINT2", "PINT3", "PINT4", "PINT5", "PINT6", "PINT7", "PINT8", "PFLT", "PFLT2", "PFLT3", "PFLT4", "PFLT5", "PFLT6", "PFLT7", "PFLT8", "PSTR", "PSTR2", "PSTR3", "PSTR4", "PSTR5", "PSTR6", "PSTR7", "PSTR8"]),
    ("IF", &[]),
    ("IFBLEND", &[]),
    ("IFBREAK", &["LV"]),
    ("IFCONTINUE", &["LV"]),
    ("IFEND", &[]),
    ("INT", &[]),
    ("INPUT", &["KEY", "PAD", "MOUSE"]),
    ("LABEL", &["#"]),
    ("LABELINFO", &["#", "LET", "EXIST"]),
    ("LET", &[]),
    ("LOAD", &["FILE", "DNO", "LET", "ID", "NO"]),
    ("LOOP", &["SET"]),
    ("LOOPBREAK", &["LV"]),
    ("LOOPCONTINUE", &["LV"]),
    ("LOOPEND", &[]),
    ("MACRO", &[]),
    ("MATH", &["LET", "SET", "SET2", "SIN", "ASIN", "SINH", "COS", "ACOS", "COSH", "TAN", "ATAN", "ATAN2", "TANH", "SQRT", "ABS", "EXP", "LOG", "LOG10", "POW", "RND"]),
    ("MENU", &["ID", "NAME", "Z", "E", "A", "CHECK", "CODE"]),
    ("MENUEND", &["ID"]),
    ("MENUINFO", &["LET", "ID", "NAME", "EXIST", "Z", "E", "A", "CHECK", "CODE"]),
    ("MOUSE", &["MODE", "TIME", "MOVE", "CLICK", "WHEEL", "X", "Y"]),
    ("MOVIE", &["FILE", "PLAY", "X", "Y", "SX", "SY", "METHOD"]),
    ("MOVIEEND", &[]),
    ("MOVIEINFO", &["PLAY", "X", "Y", "SX", "SY", "LET"]),
    ("REGINFO", &["KEY", "NAME", "LET"]),
    ("RETURN", &["RINT", "RINT2", "RINT3", "RINT4", "RINT5", "RINT6", "RINT7", "RINT8", "RFLT", "RFLT2", "RFLT3", "RFLT4", "RFLT5", "RFLT6", "RFLT7", "RFLT8", "RSTR", "RSTR2", "RSTR3", "RSTR4", "RSTR5", "RSTR6", "RSTR7", "RSTR8", "#"]),
    ("RETURNBREAK", &[]),
    ("RETURNCODE", &[]),
    ("S_FLT", &[]),
    ("S_INT", &[]),
    ("S_STR", &[]),
    ("S_VAR", &[]),
    ("SAVE", &["FILE", "DNO", "SET", "ID", "NO"]),
    ("SOUND", &["ID", "NO", "E", "FILE", "PLAY", "FADE", "START", "RESTART", "END", "LOOP", "VOLUME", "PAN", "PITCH", "SPEED"]),
    ("SOUNDEND", &["ID", "NO"]),
    ("SOUNDINFO", &["ID", "NO", "EXIST", "E", "PLAY", "VOLUME", "PAN", "PITCH", "FILE", "FILETYPE", "START", "RESTART", "END", "LOOP", "LOOPCOUNT", "TIME", "TOTALTIME", "CHANNEL", "BIT", "SAMPLING", "DATALEFT", "DATARIGHT", "LET"]),
    ("STR", &[]),
    ("SYSTEM", &["SCREEN_X1", "SCREEN_Y1", "SCREEN_X2", "SCREEN_Y2"]),
    ("TASK", &["ID", "NO", "E", "Z", "#", "SCRIPTPOS", "TEXTPOS"]),
    ("TASKEND", &["ID", "NO"]),
    ("TASKINFO", &["ID", "NO", "LET", "EXIST", "E", "Z", "FILE", "FILENO", "LINE", "GOLABEL", "GOSUBLABEL", "IFNEST", "GOSUBNEST", "LOOPNEST", "SCRIPTPOS", "TEXTPOS"]),
    ("TEXT", &["ID", "NO", "OUTPUTMODE", "WAIT", "RETURN", "PAGE", "CLICK", "AUTORETURN", "AUTOPAGE", "AUTOCLICK"]),
    ("TEXTINFO", &["ID", "NO", "OUTPUTMODE", "CX", "CY", "AUTORETURN", "AUTOPAGE", "AUTOCLICK", "LET", "SET"]),
    ("VAR", &[]),
    ("VARACT", &["SET", "LET", "CUT", "COPY", "POS", "LENGTH", "TYPE", "UPPER", "LOWER", "HANTOZEN", "ZENTOHAN", "REDIM", "DIMSIZE", "DIMSIZE2", "DIMSIZE3", "DIMSIZE4", "DIMSIZE5", "DIMSIZE6", "DIMSIZE7", "DIMSIZE8"]),
    ("VARINFO", &["SET", "LET", "TYPE", "DIMNUM", "DIMSIZE", "DIMSIZE2", "DIMSIZE3", "DIMSIZE4", "DIMSIZE5", "DIMSIZE6", "DIMSIZE7", "DIMSIZE8", "LENGTH"]),
    ("VWORD", &[]),
    ("WAIT", &["FRAME", "TIME"]),
    ("WINDOW", &["NO", "CAPTION", "X", "Y", "Z", "SX", "SY", "ACTIVE", "FULLSCREENBUTTON", "FULLSCREEN", "CLOSEMODE", "CGID", "MENUID"]),
    ("WINDOWEND", &["NO"]),
    ("WINDOWINFO", &["NO", "LET", "EXIST", "E", "ACTIVE", "CAPTION", "X", "Y", "Z", "SX", "SY", "FULLSCREEN", "CLOSEMODE"]),
    ("WORD", &[]),
    ("PRODUCT", &["COM", "LET", "PINT", "PINT2", "PINT3", "PINT4", "PINT5", "PINT6", "PINT7", "PINT8", "PSTR"]),
];

pub(super) fn commands(version: u32) -> Vec<Command> {
    COMMANDS
        .iter()
        .map(|&(name, fields)| {
            let mut attrs: Vec<_> = fields.iter().map(|k| k.to_string()).collect();
            if version == 225 && matches!(name, "WINDOW" | "WINDOWINFO") {
                let pos = attrs.iter().position(|k| k == "CLOSEMODE").unwrap();
                attrs.insert(pos, "MINIMIZE".into());
            }
            Command {
                name: name.to_owned(),
                attrs,
            }
        })
        .collect()
}

// 0x434cb0. One-based ids, fixed MAX_PATH strings, trailing FILETIME.
// Macro-only files occur in this list but have no corresponding YSTB.
pub(super) fn list(b: &[u8]) -> Result<Vec<SourceFile>> {
    let mut c = Cur::new(b, 0);
    let n = c.u32()? as usize;
    ensure!(
        (1..=99999).contains(&n) && b.len() == 4 + n * 272,
        "early YST list length"
    );
    let mut out = Vec::with_capacity(n);
    for i in 1..=n {
        let index = c.u32()?;
        ensure!(index as usize == i, "early YST index order");
        let raw = c.take(260)?;
        let len = raw
            .iter()
            .position(|b| *b == 0)
            .context("unterminated early YST path")?;
        ensure!(len > 0, "empty early YST path");
        let path = sjis(&raw[..len])?.replace('\\', "/");
        c.take(8)?;
        out.push(SourceFile {
            index,
            path,
            compiled: true,
        });
    }
    Ok(out)
}

// 0x435478. The 16-bit lookup value is an accelerator; retain the full name.
pub(super) fn labels(b: &[u8], version: u32) -> Result<Vec<Label>> {
    let mut c = Cur::new(b, 0);
    let n = c.u32()? as usize;
    let width = if version == 225 { 256 } else { 32 };
    ensure!(n <= 1 << 20 && b.len() == 4 + n * (width + 20), "early YSL length");
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let raw = c.take(width)?;
        let name = sjis(&raw[..raw.iter().position(|b| *b == 0).unwrap_or(width)])?;
        ensure!(!name.is_empty(), "empty early YSL label");
        c.u32()?;
        let offset = c.u32()?;
        let script = c.u32()?.try_into()?;
        c.take(8)?;
        out.push(Label { name, script, offset });
    }
    Ok(out)
}

// 0x434fc0: sparse 32-bit ids; one initializer replicated across an array.
pub(super) fn variables(b: &[u8]) -> Result<Vec<Variable>> {
    let mut c = Cur::new(b, 0);
    let count = c.u32()? as usize;
    ensure!(count <= 8192, "early YSV variable count");
    let mut used = [false; 8192];
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let id = c.u32()? as usize;
        ensure!(id < used.len() && !used[id], "invalid early YSV id {id}");
        used[id] = true;
        let kind = c.u8()?;
        let n = c.u8()?;
        ensure!(n <= 8, "early YSV dimension count");
        let dims = (0..n).map(|_| c.u32()).collect::<Result<Vec<_>>>()?;
        let initial = match kind {
            0 if id < 1000 => Initial::Absent,
            1 => Initial::Int(i64::from_le_bytes(c.take(8)?.try_into()?)),
            2 => Initial::Float(f64::from_le_bytes(c.take(8)?.try_into()?)),
            3 => {
                let size = c.u32()? as usize;
                Initial::Expr(c.take(size)?.to_vec())
            }
            _ => bail!("early YSV kind {kind}"),
        };
        out.push(Variable {
            scope: 1,
            group: 1,
            id: id as u16,
            script: 0,
            kind,
            dims,
            initial,
        });
    }
    ensure!(c.done(), "early YSV trailing bytes");
    Ok(out)
}

// Stable blocks in the SDK, before drag/drop, serial counters, text count
// and the two aggregate pad-button arrays were inserted.
pub(super) fn system() -> Vec<(&'static str, u8, &'static [u32])> {
    let sdk = builtin(255).unwrap().system;
    [&sdk[..14], &sdk[32..59], &sdk[60..243], &sdk[244..407], &sdk[408..534]].concat()
}

// Early expressions are whitespace-delimited postfix. Convert only the
// operands and reuse the common stack evaluator for precedence and typing.
pub(super) fn expression_tokens(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut b = bytes.split(|b| *b == 0).next().unwrap();
    let mut out = Vec::new();
    let mut emit = |op: u8, p: &[u8]| -> Result<()> {
        out.push(op);
        out.extend(u16::try_from(p.len())?.to_le_bytes());
        out.extend(p);
        Ok(())
    };
    while !b.is_empty() {
        let op = b[0];
        b = &b[1..];
        if op == b' ' {
            continue;
        }
        if op == b'M' {
            let q = *b.first().context("missing early string literal")?;
            ensure!(matches!(q, b'"' | b'\'' | b'`'), "early string delimiter");
            let mut end = 1;
            while b.get(end).is_some_and(|v| *v != q) {
                end += if matches!(b[end],0x81..=0x9f|0xe0..=0xfc) { 2 } else { 1 };
            }
            emit(op, b.get(..=end).context("unterminated early literal")?)?;
            b = &b[end + 1..];
            continue;
        }
        let n = b.iter().position(|v| *v == b' ').unwrap_or(b.len());
        let p = &b[..n];
        b = b[n..].trim_ascii_start();
        match op {
            b'I' if p.contains(&b'.') => emit(b'F', &std::str::from_utf8(p)?.parse::<f64>()?.to_le_bytes())?,
            b'I' => emit(op, &std::str::from_utf8(p)?.parse::<i64>()?.to_le_bytes())?,
            b'F' => emit(op, &std::str::from_utf8(p)?.parse::<f64>()?.to_le_bytes())?,
            b'H' => {
                let (convert, p) = match p {
                    [b'$', b'@', ..] => (Some(b's'), &p[1..]),
                    [b'@', b'$', ..] => (Some(b'i'), &p[1..]),
                    _ => (None, p),
                };
                ensure!(p.len() == 6, "early variable operand");
                let id = std::str::from_utf8(&p[1..])?.parse::<u16>()?.to_le_bytes();
                let kind = if let Some(next) = b.strip_prefix(b"(") {
                    b = next;
                    b'V'
                } else if b == b"V" || b == b"V " {
                    b = &[];
                    b'v'
                } else {
                    b'H'
                };
                let sigil = if convert == Some(b's') { b'#' } else { p[0] };
                emit(kind, &[sigil, id[0], id[1]])?;
                if convert == Some(b'i') {
                    ensure!(kind == b'H', "indexed string conversion");
                    emit(b'i', &[])?;
                }
            }
            _ => {
                ensure!(p.is_empty(), "early expression operator {op:#x}");
                emit(op, &[])?;
            }
        }
    }
    Ok(out)
}

// 0x4371ac, codes used by the early _INP table. The wheel aliases and
// keypad order differ from the host's virtual-key name translation.
fn key_table() -> [u8; 126] {
    let mut t = [0; 126];
    for (group, code) in t[..20].chunks_mut(4).zip([1, 2, 4, 5, 6]) {
        group.fill(code);
    }
    t[20..46].copy_from_slice(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    t[46..56].copy_from_slice(b"0123456789");
    for (i, n) in t[56..80].iter_mut().enumerate() {
        *n = 0x70 + i as u8;
    }
    t[80..95].copy_from_slice(b"`abcdefghikmjon");
    t[95..].copy_from_slice(&[
        8, 9, 13, 32, 16, 17, 18, 37, 39, 38, 40, 45, 46, 47, 145, 144, 27, 33, 34, 189, 222, 220, 192, 219, 187, 186,
        221, 188, 190, 191, 226,
    ]);
    t
}
pub(super) fn key(id: u16) -> Result<u8> {
    key_table()
        .get(usize::from(id).wrapping_sub(387))
        .copied()
        .context("early key index")
}

pub(super) fn supports(version: u32) -> bool {
    matches!(version, 220 | 225)
}

pub(super) fn version(b: &[u8], files: usize) -> Result<u32> {
    let mut c = Cur::new(b, 0);
    ensure!(
        c.u32()? as usize == files + 1 && c.u32()? == 1,
        "early YST script count/entry"
    );
    c.u32()?; // project text count
    let version = c.u32()?;
    ensure!(c.done() && supports(version), "unsupported early YU-RIS {version}");
    Ok(version)
}

pub(super) fn macro_source(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.eq_ignore_ascii_case("macro.yst") || name.eq_ignore_ascii_case("macro.txt")
}

pub(super) fn arguments(
    c: &mut Cur<'_>,
    res: &[u8],
    cmd: &Command,
    argc: u8,
    shape: Shape,
    remaining: &mut usize,
) -> Result<Vec<Arg>> {
    // 0x4290dc reads the line ordinal at +8, then advances by argc * 16.
    // Its descriptor has no expression payload. In later versions the same
    // field instead controls whether to prepare text or terminate a line.
    if shape == Shape::ReturnCode {
        ensure!(argc == 1, "early RETURNCODE argument count");
        c.take(16)?;
        return Ok(vec![Arg {
            id: 0,
            kind: 0,
            op: 0,
            size: 0,
            data: vec![],
        }]);
    }
    let mut args = Vec::with_capacity(argc.into());
    for i in 0..argc {
        let id = c.u32()?;
        let flags = c.u32()?;
        let size = c.u32()?;
        let offset = c.u32()? as usize;
        // The YSL index supplies LABEL names. GO's second descriptor is a
        // cached destination, not a second argument to the named jump.
        if cmd.name == "LABEL" || (cmd.name == "GO" && i == 1) {
            continue;
        }
        let branch = shape == Shape::Branch && i != 0;
        let data = if branch || size == 0 {
            Vec::new()
        } else {
            *remaining = remaining
                .checked_sub(size as usize)
                .context("early YSTB argument budget")?;
            res.get(offset..offset.checked_add(size as usize).context("early argument overflow")?)
                .context("early argument outside section")?
                .to_vec()
        };
        let op = if branch { 0 } else { u8::try_from(flags >> 8)? };
        ensure!(op <= 8, "early assignment operator");
        args.push(Arg {
            id: if branch { 0 } else { id.try_into()? },
            kind: flags as u8,
            op,
            size,
            data,
        });
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|n| n.to_le_bytes()).collect()
    }

    fn inline(version: u32, ops: &[(u8, &[(u32, &[u8])])]) -> Vec<u8> {
        let mut code = vec![];
        let mut pool = vec![];
        for (line, (op, args)) in ops.iter().enumerate() {
            code.extend([*op, args.len() as u8]);
            code.extend((line as u32 + 1).to_le_bytes());
            for (id, expr) in *args {
                if *op == 50 {
                    code.extend(words(&[0, 0, 1, 1]));
                } else {
                    code.extend(words(&[*id, 3, expr.len() as u32, pool.len() as u32]));
                    pool.extend_from_slice(expr);
                }
            }
        }
        let mut b = b"YSTB".to_vec();
        b.extend(words(&[
            version,
            code.len() as u32,
            pool.len() as u32,
            32 + code.len() as u32,
            0,
            0,
            0,
        ]));
        b.extend(code);
        b.extend(pool);
        b
    }

    fn names(version: u32) -> Names<'static> {
        Names {
            version,
            system: &[],
            codes: None,
            absent: Default::default(),
        }
    }

    #[test]
    fn early_line_ordinal_is_not_expression_size_or_two_empty_cg_commands() {
        let b = inline(
            220,
            &[
                (74, &[(0, b"One")]),
                (50, &[(0, b"")]),
                (74, &[(0, b"Two")]),
                (50, &[(0, b"")]),
                (8, &[]),
            ],
        );
        let table = commands(220);
        let s = script(&b, [0; 4], &table).unwrap();
        let lines = lower(&s, &table, &names(220), &BTreeMap::new()).unwrap();
        assert_eq!(lines.len(), 5);
        assert!(matches!(&lines[1],(2,Stmt::Code(s)) if s=="RETURNCODE[]"));
        assert!(matches!(&lines[2],(3,Stmt::Text(s)) if s=="Two"));
        assert!(matches!(&lines[4],(5,Stmt::Code(s)) if s=="END[]"));
    }

    #[test]
    fn early_postfix_and_sparse_array_initializer() {
        let n = names(220);
        assert_eq!(
            expression(b"H@01000 ( I2 , I3 ) I0.5 + ", &n).unwrap(),
            "@V1000(2,3) + 0.5"
        );
        assert_eq!(expression(b"H@01000 V ", &n).unwrap(), "@V1000()");
        assert_eq!(expression(b"H$@01001 ", &n).unwrap(), "$@V1001");
        assert_eq!(expression(b"M\"\x93\xfa \x96\x7b\" ", &n).unwrap(), "\"日 本\"");
        assert!(expression(b"M\"\x93", &n).is_err());
        let mut vars = words(&[1, 1000]);
        vars.extend([1, 2]);
        vars.extend(words(&[4, 5]));
        vars.extend((-7i64).to_le_bytes());
        assert_eq!(
            global_declarations(&variables(&vars).unwrap(), &n).unwrap(),
            ["G_INT[@V1000(4,5)=-7]"]
        );
        vars.pop();
        assert!(variables(&vars).is_err());
        assert_eq!(system()[33].0, "_SYSTEM_VERSION");
        assert_eq!(system()[387].0, "_CODE_MOUSE_L");
    }

    #[test]
    fn early_index_requires_consistent_versions_and_instruction_offsets() {
        let mut index = words(&[1, 1]);
        index.extend(b"test.yst");
        index.resize(276, 0);
        let mut label = words(&[1]);
        label.push(b'L');
        label.resize(36, 0);
        label.extend(words(&[0, 1, 1, 0, 0]));
        let read = |v: u32| {
            project(&mut |file| {
                Ok(match file {
                    "yst_list.ybn" => Some(index.clone()),
                    "yst.ybn" => Some(words(&[2, 1, 0, v])),
                    "yst00001.ybn" => Some(inline(220, &[(8, &[])])),
                    "ysl.ybn" => Some(label.clone()),
                    _ => None,
                })
            })
        };
        assert!(read(220).is_err()); // offset 1 falls in the middle of END
        assert!(read(225).is_err());
        assert!(read(226).is_err());
        assert!(labels(&label, 225).is_err());
        let mut config = b"YSCF0001".to_vec();
        config.extend(words(&[0, 1, 0, 800, 600]));
        assert_eq!(project_config(&config).unwrap().canvas, [800, 600]);
    }

    // Constructed from the beta-2 release notes and the adjacent stock
    // attribute order. No claim of an original 0.225 data sample.
    #[test]
    fn modeled_225_minimize_readback_branches_across_scripts_to_long_label() {
        use crysirror_runtime::{AdapterRegistry, Project, Runtime};
        let root = tempfile::tempdir().unwrap();
        let save = tempfile::tempdir().unwrap();
        let dir = root.path().join("ysbin");
        std::fs::create_dir(&dir).unwrap();
        let write = |file: &str, b: Vec<u8>| std::fs::write(dir.join(file), b).unwrap();
        let mut index = words(&[2]);
        for (i, path) in ["main.yst", "next.yst"].iter().enumerate() {
            index.extend(words(&[i as u32 + 1]));
            index.extend(path.as_bytes());
            index.resize(4 + (i + 1) * 272, 0);
        }
        write("yst_list.ybn", index);
        write("yst.ybn", words(&[3, 1, 0, 225]));
        let target = "A".repeat(200);
        let mut label = words(&[1]);
        label.extend(target.as_bytes());
        label.resize(260, 0);
        label.extend(words(&[0, 0, 2, 0, 0]));
        write("ysl.ybn", label);
        write(
            "yst00001.ybn",
            inline(
                225,
                &[
                    (28, &[(0, b"H@01000 "), (1, b"I0 ")]),
                    (71, &[(10, b"I1 ")]),
                    (73, &[(12, b"I1 "), (1, b"H@01000 ")]),
                    (23, &[(0, b"H@01000 I1 = "), (0, b""), (0, b"")]),
                    (21, &[(0, format!("M\"{target}\" ").as_bytes()), (0, b"")]),
                    (27, &[]),
                    (8, &[]),
                ],
            ),
        );
        write("yst00002.ybn", inline(225, &[(30, &[(0, b"")]), (8, &[])]));
        let config = crate::YstConfig {
            scripts: vec![],
            canvas: [320, 240],
            sound: false,
            compiled: Some("ysbin".into()),
        };
        let p: Project = serde_json::from_value(serde_json::json!({"schema":2,"name":"early","content_revision":"1",
            "assets":"game","canvas":[320,240],"clients":[{"name":"game","game":"early",
            "adapter":crate::YST_ENGINE_ID,"config":config}]}))
        .unwrap();
        let mut registry = AdapterRegistry::default();
        crate::register(&mut registry).unwrap();
        let mut rt = Runtime::with_asset_root(p, root.path(), save.path(), registry).unwrap();
        for _ in 0..240 {
            rt.tick(17, Default::default()).unwrap();
            let s = &rt.inspect()["sessions"][0]["native"];
            if s["halted"] == true {
                assert_eq!(s["path"], "next.yst", "{s}");
                assert_eq!(s["line"], 2);
                return;
            }
            // Allow the asynchronous project loader to make progress.
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("early script failed to halt: {}",rt.inspect());
    }
}
