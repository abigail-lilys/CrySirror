// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! wamsoft plugin facades driven from TJS through the real adapter.
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
};
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;

fn fixture(source: &str) -> (tempfile::TempDir, Runtime) {
    fixture_with(source, &[])
}

fn fixture_with(source: &str, files: &[(&str, &[u8])]) -> (tempfile::TempDir, Runtime) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("assets")).unwrap();
    for (name, bytes) in files {
        std::fs::write(d.path().join("assets").join(name), bytes).unwrap();
    }
    std::fs::write(d.path().join("assets/startup.tjs"), source).unwrap();
    let path = d.path().join("project.json");
    let p = serde_json::from_value(json!({"schema":2,"name":"wamsoft plugins","content_revision":"1","canvas":[32,32],"assets":"assets","clients":[{"name":"native","adapter":"krkr","game":"synthetic-plugins","config":{"canvas":[32,32]}}]})).unwrap();
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let r = Runtime::with_registry(p, &path, &d.path().join("state"), registry).unwrap();
    (d, r)
}

fn finish(r: &mut Runtime, marker: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        let tail = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        if tail.contains(marker) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{}", r.inspect());
        std::thread::yield_now();
    }
}

#[test]
fn system_ex_environment_url_registry_and_folders() {
    let (_dir, mut runtime) = fixture(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        Plugins.link("systemEx.dll");
        check(Plugins.getStatus("systemex.dll").kind == "engine_facade", "status");
        check(System.writeEnvValue("CRYSIRROR_SYSTEMEX_PROBE", "one") == "", "old env value");
        check(System.readEnvValue("crysirror_systemex_probe") == "one", "env overlay");
        check(System.writeEnvValue("CRYSIRROR_SYSTEMEX_PROBE", "two") == "one", "previous value");
        check(System.expandEnvString("a%CRYSIRROR_SYSTEMEX_PROBE%b%NO_SUCH_VAR_X%") == "atwob%NO_SUCH_VAR_X%", "expand");
        check(System.urlencode("a b~日") == "a%20b~%E6%97%A5", "urlencode utf8");
        check(System.urlencode("日", false) == "%93%FA", "urlencode cp932");
        check(System.urldecode("a%20b%E6%97%A5") == "a b日", "urldecode utf8");
        check(System.urldecode("%93%FA", false) == "日", "urldecode cp932");
        var bad = false; try { System.urldecode("%2"); } catch(e) { bad = true; }
        check(bad, "short escape");
        check(System.readRegValue("HKEY_CURRENT_USER\\Software\\Probe\\Name") === void, "absent key");
        System.writeRegValue("HKEY_CURRENT_USER\\Software\\Probe\\Name", "value");
        System.writeRegValue("HKEY_CURRENT_USER\\Software\\Probe\\Count", 0x100000002);
        check(System.readRegValue("hkey_current_user\\software\\probe\\name") == "value", "reg string");
        check(System.readRegValue("HKEY_CURRENT_USER\\Software\\Probe\\Count") == 2, "reg dword");
        check(System.readRegValue("HKEY_LOCAL_MACHINE\\Software\\Probe\\Name") === void, "other hive");
        check(System.getKnownFolderPath("SavedGames") == "file://./savedata/savedgames", "saved games");
        check(System.getKnownFolderPath("Windows") == "", "outside save root");
        check(System.getKnownFolderPath("NoSuchFolder") === void, "unknown name");
        check(System.getKnownFolderPath(<% fd d3 9a d0 23 8f 46 af ad b4 6c 85 48 03 69 c7 %>) == "file://./savedata/personal", "guid");
        check(System.getOSVersion() === void, "os version");
        check(System.addDllDirectory("x") == 0 && System.llsUserDirs == 0x400, "dll dirs");
        Debug.message("systemex-complete");
    "#,
    );
    finish(&mut runtime, "systemex-complete");
}

#[test]
fn binary_stream_round_trips_integers_strings_and_zlib() {
    let text: Vec<u8> = (0..1000).map(|i| b'a' + (i % 26) as u8).collect();
    let (_dir, mut runtime) = fixture_with(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        Plugins.link("binaryStream.dll");
        var w = new BinaryStream("savedata/bin.dat", BinaryStream.bsWrite);
        check(w.mode == BinaryStream.bsWrite && w.storage == "savedata/bin.dat", "open state");
        check(w.writeI8(0x1ff) == 1, "i8");
        check(w.writeI16BE(0x1234) == 2, "i16be");
        check(w.writeI32LE(-2) == 4, "i32le");
        check(w.writeI64BE(-3) == 8, "i64be");
        check(w.write("A") == 4, "string with NUL");
        check(w.write(<% 01 02 03 %>) == 3, "octet");
        check(w.tell() == 22, "tell");
        w.close();
        check(w.mode == -1, "closed");
        var r = new BinaryStream("savedata/bin.dat");
        check(r.readI8() == 0xff, "read i8");
        check(r.readI16BE() == 0x1234, "read i16be");
        check(r.readI32LE() == 0xfffffffe, "unsigned i32");
        check(r.readI64BE() == -3, "signed i64");
        check(r.readI32LE() == 0x41, "utf16 + nul");
        var tail = r.read(10);
        check(tail.length == 3 && tail[2] == 3, "short read");
        check(r.read(1) === void && r.readI8() === void, "eof");
        check(r.seek(-2, BinaryStream.bsSeekEnd) == 20, "seek end");
        check(r.readI32BE() == 0x02030000, "zero-filled BE short int");
        r.close();

        var a = new BinaryStream("savedata/bin.dat", BinaryStream.bsAppend);
        a.writeI8(9); a.close();
        var u = new BinaryStream("savedata/bin.dat", BinaryStream.bsUpdate);
        u.writeI8(7); u.close();
        r.open("savedata/bin.dat", BinaryStream.bsRead);
        check(r.readI8() == 7, "update overwrote");
        r.seek(0, BinaryStream.bsSeekEnd);
        check(r.tell() == 23, "append extended");
        r.close();

        var z = new BinaryStream("savedata/z.dat", BinaryStream.bsWrite);
        var calls = 0;
        z.setProgressCallback(function(s, n) { calls++; return false; });
        var elm = %[md5:true];
        var n = z.compress("data.txt", elm);
        check(n > 0 && elm.read == 1000 && calls == 1, "compress");
        check(elm.hash == 0x9a1bab78, "adler32 of the source");
        z.close();
        var d = new BinaryStream("savedata/plain.dat", BinaryStream.bsWrite);
        var e2 = %[];
        check(d.decompress("savedata/z.dat", e2) == 1000, "decompress size");
        check(e2.hash == elm.hash, "hash of inflated data");
        d.close();
        var bad = false; try { new BinaryStream("missing.bin"); } catch(e) { bad = true; }
        check(bad, "missing storage");
        bad = false; try { d.setFilter("filter.dll"); } catch(e) { bad = true; }
        check(bad, "filter DLL");
        Debug.message("binarystream-complete");
    "#,
        &[("data.txt", &text)],
    );
    finish(&mut runtime, "binarystream-complete");
}

#[test]
fn memfile_media_backs_storage_readers_writers_and_queries() {
    let (_dir, mut runtime) = fixture(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        var bad = false; try { Storages.isExistentStorage("mem://./x"); } catch(e) { bad = true; }
        check(bad, "unlinked media");
        Plugins.link("memfile.dll");
        Plugins.link("binaryStream.dll");
        Plugins.link("fstat.dll");
        check(!Storages.isExistentStorage("mem://./dir/a.bin"), "absent");
        var w = new BinaryStream("mem://./dir/a.bin", BinaryStream.bsWrite);
        w.writeI32LE(0x04030201); w.close();
        check(Storages.isExistentStorage("mem://./dir/a.bin"), "written");
        check(Storages.isExistMemoryFile("dir/a.bin") && Storages.isExistMemoryDirectory("dir"), "query");
        var info = Storages.getMemoryFileInfo("dir/a.bin");
        check(info.name == "a.bin" && info.size == 4 && info.isDirectory == 0, "info");
        var data = Storages.getMemoryFileData("dir/a.bin");
        check(data.length == 4 && data[3] == 4, "data");
        ["line"].save("mem://./dir/t.txt");
        var lines = [].load("mem://./dir/t.txt");
        check(lines[0] == "line", "text round trip");
        var list = Storages.dirlist("mem://./dir/");
        check(list.count == 2, "listing");
        var entries = Storages.getMemoryDirectory("");
        check(entries === void, "root is not addressable");
        entries = Storages.getMemoryDirectory("dir");
        check(entries.count == 2 && entries[0].name == "a.bin", "directory");
        check(!Storages.deleteMemoryFile("dir/a.bin"), "nested delete is a native no-op");
        check(!Storages.deleteMemoryDirectory("dir"), "non-empty");
        var r = new BinaryStream("mem://./top.bin", BinaryStream.bsWrite); r.close();
        check(Storages.getMemoryFileData("top.bin") === void, "empty data");
        check(Storages.deleteMemoryFile("top.bin") && !Storages.isExistMemoryFile("top.bin"), "delete");
        bad = false; try { new BinaryStream("mem://./missing/x.bin"); } catch(e) { bad = true; }
        check(bad && Storages.isExistMemoryDirectory("missing"), "failed open created its parent");
        bad = false; try { Storages.isExistentStorage("mem://other/x"); } catch(e) { bad = true; }
        check(bad, "domain");
        Debug.message("memfile-complete");
    "#,
    );
    finish(&mut runtime, "memfile-complete");
}

#[test]
fn minizip_writes_lists_extracts_and_mounts_archives() {
    let text: Vec<u8> = b"zip member ".repeat(50);
    let (dir, mut runtime) = fixture_with(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        Plugins.link("minizip.dll");
        Plugins.link("fstat.dll");
        var z = new Zip();
        z.open("savedata/out.zip");
        check(z.add("data.txt", "docs/data.txt"), "add deflate");
        check(z.add("data.txt", "plain.txt", 0, void, Zip.CompressionMethodDeflate, 1), "add stored");
        var bad = false; try { z.add("missing.txt", "x"); } catch(e) { bad = true; }
        check(bad, "missing source");
        check(z.add("data.txt", "x", 2, "secret", Zip.CompressionMethodBzip2), "encrypted BZIP2");
        z.close();
        bad = false; try { z.open("savedata/out.zip"); } catch(e) { bad = (e.message.indexOf("exists.") >= 0); }
        check(bad, "existing archive needs overwrite");
        z.open("savedata/out.zip", 2);
        check(z.add("data.txt", "late.txt", 9), "append");
        z.close();

        var u = new Unzip();
        u.open("savedata/out.zip");
        var list = u.list();
        check(list.count == 4 && list[2].crypted, "four members");
        check(list[0].filename == "docs/data.txt" && list[0].deflated == 1 && list[0].uncompressed_size == 550, "deflated member");
        check(list[1].deflated == 0 && list[1].compressed_size == 550 && list[1].date === void, "stored member without date");
        check(list[3].deflateLevel == 1 && list[3].date instanceof "Date", "level bits and date");
        check(!u.extract("x", "savedata/fail.txt", "wrong") && !Storages.isExistentStorage("savedata/fail.txt"), "wrong password");
        check(u.extract("x", "savedata/plain.txt", "secret"), "correct password");
        check(u.extract("DOCS\\DATA.TXT", "savedata/copy.txt"), "case-insensitive extract");
        check(!u.extract("absent.txt", "savedata/none.txt"), "absent member");
        u.close();
        check(Storages.isExistentStorage("savedata/copy.txt"), "extracted");

        check(Storages.mountZip("arc", "savedata/out.zip"), "mount");
        check(Storages.isExistentStorage("zip://arc/docs/data.txt"), "media exists");
        check(!Storages.isExistentStorage("zip://other/docs/data.txt"), "unknown domain");
        var lines = [].load("zip://arc/plain.txt");
        check(lines[0].substr(0, 10) == "zip member", "media text read");
        var root = Storages.dirlist("zip://arc/");
        check(root.count == 3 && root[0] == "plain.txt", "root listing");
        check(Storages.dirlist("zip://arc/docs/")[0] == "data.txt", "sub listing");
        bad = false; try { ["x"].save("zip://arc/new.txt"); } catch(e) { bad = true; }
        check(bad, "read-only media");
        check(Storages.unmountZip("arc") && !Storages.unmountZip("arc"), "unmount");
        Debug.message("minizip-complete");
    "#,
        &[("data.txt", &text)],
    );
    finish(&mut runtime, "minizip-complete");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    let saved = storage.read(&VfsPath::new(Mount::Save, "out.zip").unwrap()).unwrap();
    // Readable by an independent reader: the end record names four members.
    let end = saved.len() - 22;
    assert_eq!(&saved[end..end + 4], b"PK\x05\x06");
    assert_eq!(u16::from_le_bytes([saved[end + 10], saved[end + 11]]), 4);
    if let Some(path) = std::env::var_os("CRYSIRROR_MINIZIP_OUT") {
        std::fs::write(path, &saved).unwrap();
    }
    drop(dir);
}

#[test]
fn area_average_and_long_exposure_work_on_layer_pixels() {
    let (_dir, mut runtime) = fixture(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        Plugins.link("layerExAreaAverage.dll");
        Plugins.link("layerExLongExposure.dll");
        var w = new Window(); var base = new Layer(w, null);
        var src = new Layer(w, base); src.setImageSize(4, 2); src.fillRect(0, 0, 4, 2, 0xffc80000);
        var dst = new Layer(w, base); dst.setImageSize(2, 1); dst.fillRect(0, 0, 2, 1, 0xff000000);
        dst.stretchCopyAA(0, 0, 2, 1, src, 0, 0, 4, 2);
        check(dst.getMainPixel(0, 0) == 0xc80000, "area average " + "%06x".sprintf(dst.getMainPixel(0, 0)));
        var bad = false; try { dst.stretchCopyAA(0, 0, 8, 1, src, 0, 0, 4, 2); } catch(e) { bad = true; }
        check(bad, "enlargement");

        var e = new Layer(w, base); e.setImageSize(2, 1);
        bad = false; try { e.snapExposure(); } catch(x) { bad = true; }
        check(bad, "snap before init");
        e.fillRect(0, 0, 2, 1, 0xff102030);
        e.initExposure(); e.snapExposure();
        e.fillRect(0, 0, 2, 1, 0xff302010);
        e.snapExposure();
        var st = e.statExposure();
        check(st.min_r == 0x40 && st.max_r == 0x40 && st.max_a == 510, "stat");
        e.copyExposure(%[min_r:0, max_r:0x80, min_g:0, max_g:0x40, min_b:0, max_b:0x40, min_a:0, max_a:510]);
        check(e.getMainPixel(0, 0) == 0x7fffff, "copy " + "%06x".sprintf(e.getMainPixel(0, 0)));
        e.copyExposure();
        check(e.getMainPixel(1, 0) == 0xffffff, "equal range renders 0xff");
        e.setImageSize(3, 1);
        bad = false; try { e.snapExposure(); } catch(x) { bad = true; }
        check(bad, "size change");
        e.termExposure();
        Debug.message("layer-plugins-complete");
    "#,
    );
    finish(&mut runtime, "layer-plugins-complete");
}

/// Test-only 1024-bit key; signatures made with OpenSSL RSA-PSS/SHA-256, salt 32.
const SIG_PUBLIC_KEY: &str = "-----BEGIN PUBLIC KEY-----\nMIGfMA0GCSqGSIb3DQEBAQUAA4GNADCBiQKBgQClsC3XoIAyGz5tFQo2mbkc5+Nz\nBzRSnLnIwh4BCb1D24RThO0V28W/sk1+9tQcyv8Jv0XgXWOoX8OAuY2AzuJKWEmX\n7WzJs6PC5MJTVkHbjA0Z6ZzBreHZbg9idKX0w2+HbrgZOo0z+50YnPf+Aqcq/LMl\nZap9YeQBztKB2YaxkwIDAQAB\n-----END PUBLIC KEY-----\n";
const SIG_DATA: &str = "C48w2FVMwXAmTN3VEKGvq+1jmVkfeBneX5Rv6jrFDeQqF86OXHZFkQiiUiQ/Icq4aM7lIPJhgCv7qDkVRIdci2+LfnPrcY2pH0Dz2DjJH3gL6wzTf8B3XBFXWWAZ8r4vA/dnRpz+Ldr2wiElOMryrTa2bhyk0Eb7yzfRIAtYZqY=";
const SIG_EXE: &str = "oZpaMrsBzvAvB0veIwEsUlqCF+b/jSGTla9HxyWyTOi50UwKADQJs1Z5hXVfolTyGHpU05u4EoHIUKffP/UrkYQcmd6vKEH2yVJxcCbDmxZ7RwAReXE14FmYX3M8KtkGXx0fG68ZVbkAwcNBx6F/8d2ej1YzNxiQfmY3bryHc4s=";

#[test]
fn sigcheck_verifies_separate_and_embedded_signatures_on_workers() {
    let header = "-- SIGNATURE - SHA256/PSS/RSA --";
    let separate = format!("{header}\n{SIG_DATA}\n");
    let mut exe = b"MZ".to_vec();
    exe.resize(64, 0);
    exe.extend_from_slice(b"XOPT_EMBED_AREA_");
    exe.resize(128, 0);
    exe.extend_from_slice(b"XRELEASE_SIG____\0\0\0\0");
    exe.extend_from_slice(format!("{header}{SIG_EXE}").as_bytes());
    exe.push(0);
    exe.resize(1024, 0);
    exe.extend_from_slice(b"XP3\x0d\x0a\x20\x0a\x1a\x8b\x67\x01archive tail");
    let key = SIG_PUBLIC_KEY.replace('\n', "\\n");
    let source = format!(
        r#"
        function check(ok, what) {{ if(!ok) throw new Exception(what); }}
        Plugins.link("sigcheck.dll");
        var key = "{key}";
        var w = new Window();
        var results = %[], progress = [];
        w.onCheckSignatureProgress = function(h, info, p) {{ progress.add(info + ":" + p); }};
        w.onCheckSignatureDone = function(h, info, result, msg) {{
            results[info] = result + (msg === void ? "" : ":" + msg);
            if (results.data !== void && results.exe !== void
                && results.bad !== void && results.missing !== void && results.nokey !== void) {{
                check(results.data == "1", "separate " + results.data);
                check(results.exe == "1", "embedded " + results.exe);
                check(results.bad == "0", "mismatch " + results.bad);
                check(results.missing == "-2:not exist:none.bin", "missing " + results.missing);
                check(results.nokey == "-2:Specify public key", "no key " + results.nokey);
                check(progress.find("data:0") >= 0 && progress.find("data:100") >= 0, "progress " + progress.join(","));
                check(results.stopped === void, "stopped check delivered an event");
                Debug.message("sigcheck-complete");
            }}
        }};
        var h0 = w.checkSignature("data.bin", key, "data");
        var h1 = w.checkSignature("game.exe", key, "exe");
        var h2 = w.checkSignature("other.bin", key, "bad");
        var h3 = w.checkSignature("none.bin", key, "missing");
        var h4 = w.checkSignature("data.bin", "", "nokey");
        check(h0 == 0 && h1 == 1 && h4 == 4, "handlers");
        var h5 = w.checkSignature("data.bin", key, "stopped");
        w.stopCheckSignature(h5);
        w.cancelCheckSignature(99);
    "#
    );
    let files: [(&str, &[u8]); 5] = [
        ("data.bin", b"crysirror sigcheck payload\n"),
        ("data.bin.sig", separate.as_bytes()),
        ("other.bin", b"crysirror sigcheck payload?\n"),
        ("other.bin.sig", separate.as_bytes()),
        ("game.exe", &exe),
    ];
    let (_dir, mut runtime) = fixture_with(&source, &files);
    finish(&mut runtime, "sigcheck-complete");
}

#[test]
fn host_boundary_plugins_answer_native_failure_values_and_gate_passes() {
    let (_dir, mut runtime) = fixture(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        Plugins.link("fpslimit.dll");
        Plugins.link("stdio.dll");
        Plugins.link("console.dll");
        Plugins.link("shellExecute.dll");
        Plugins.link("process.dll");
        check(System.fpslimit == 1000, "default limit");
        System.fpslimit = 0;
        check(System.fpslimit == 1000, "zero is 1000");
        System.fpslimit = 10;
        check(System.stdioState == 6, "stdio state");
        System.stdout("hello out");
        System.stderr("hello err");
        check(System.stdin() == "", "stdin");
        var w = new Window();
        check(w.shellExecute("notepad.exe", "") == -1, "window launch");
        check(w.commandExecute("cmd.exe", "/c dir") == -1, "window command");
        var r = System.commandExecute("cmd.exe", "/c dir");
        check(r.status == "error" && r.stdout.count == 0 && r.exitcode === void, "system command");
        var p = new Process();
        check(!p.execute("a.exe") && p.status == 0 && !p.sendSignal(false), "process");
        var ticks = 0;
        System.addContinuousHandler(function(tick) {
            if (++ticks == 3) { Debug.message("passes:" + ticks); }
        });
        Debug.message("host-plugins-linked");
    "#,
    );
    finish(&mut runtime, "host-plugins-linked");
    // At 10 fps, passes start at most every 100 ms of host time.
    for _ in 0..25 {
        runtime.tick(10, InputFrame::default()).unwrap();
    }
    let tail = runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(tail.contains("[stdout] hello out") && tail.contains("[stderr] hello err"), "{tail}");
    assert!(tail.contains("attach console failed"), "{tail}");
    assert!(tail.contains("declined by the player"), "{tail}");
    assert!(!tail.contains("passes:3"), "fpslimit admitted too many passes: {tail}");
    for _ in 0..20 {
        runtime.tick(10, InputFrame::default()).unwrap();
    }
    let tail = runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(tail.contains("passes:3"), "{tail}");
}

#[test]
fn expat_parser_calls_back_with_expat_granularity() {
    let (_dir, mut runtime) = fixture_with(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        Plugins.link("expat.dll");
        class Collect extends XMLParser {
            var log = [];
            function Collect() { super.XMLParser(); }
            function startElement(name, attrs) { log.add("<" + name + (attrs.k === void ? "" : " k=" + attrs.k)); }
            function endElement(name) { log.add("/" + name); }
            function characterData(text) { log.add("t:" + (text == "\n" ? "NL" : text)); }
            function defaultHandler(text) { log.add("d:" + text.length); }
        }
        var p = new Collect();
        check(p.errorCode == 0 && p.errorString == "" && p.currentByteIndex == -1, "fresh");
        check(p.parse("<?xml version='1.0'?><r k='a&amp;b'>x\ny<!--c--></r>"), "parse");
        check(p.log.join(",") == "d:21,<r k=a&b,t:x,t:NL,t:y,d:8,/r", p.log.join(","));
        var sink = %[ items: [] ];
        sink.startElement = function(name, attrs) { items.add(name); } incontextof sink;
        var q = new XMLParser(sink);
        check(!q.parse("<a>\n<b></c></a>"), "mismatch fails");
        check(q.errorCode == 7 && q.errorString == "mismatched tag" && q.currentLineNumber == 2, "error " + q.errorCode + q.errorString + q.currentLineNumber);
        check(sink.items.join(",") == "a,b", "events before the error");
        check(q.parseStorage("doc.xml") && sink.items.join(",") == "a,b,root,leaf", "storage " + sink.items.join(","));
        var thrown = false;
        // A Dictionary context answers void for absent names (krkrz
        // tjsDictionary.cpp PropGet), so the callback names global explicitly.
        var thrower = %[];
        thrower.startElement = function() { throw new global.Exception("stop"); } incontextof thrower;
        var r = new XMLParser(thrower);
        try { r.parse("<a/>"); } catch(e) { thrown = e.message == "stop"; }
        check(thrown, "callback exception propagates");
        Debug.message("expat-complete");
    "#,
        &[("doc.xml", "\u{feff}<root><leaf/></root>".as_bytes())],
    );
    finish(&mut runtime, "expat-complete");
}

#[test]
fn layer_ex_save_analyses_writers_and_window_saves() {
    let (_dir, mut runtime) = fixture(
        r#"
        function check(ok, what) { if(!ok) throw new Exception(what); }
        Plugins.link("layerExSave.dll");
        var w = new Window(); var base = new Layer(w, null);
        var l = new Layer(w, base); l.setImageSize(6, 4);
        l.fillRect(0, 0, 6, 4, 0x00000000); l.fillRect(1, 1, 3, 2, 0xff336699);
        var r = l.getCropRect();
        check(r.x == 1 && r.y == 1 && r.w == 3 && r.h == 2, "crop " + r.x + "," + r.y + "," + r.w + "," + r.h);
        var empty = new Layer(w, base); empty.setImageSize(2, 2); empty.fillRect(0, 0, 2, 2, 0);
        check(empty.getCropRect() === void, "blank crop");
        var other = new Layer(w, base); other.assignImages(l); other.fillRect(5, 3, 1, 1, 0xff000000);
        r = other.getDiffRect(l);
        check(r.x == 5 && r.y == 3 && r.w == 1 && r.h == 1, "diff rect");
        check(other.getDiffPixel(l) == 1, "diff count");
        check(other.getDiffPixel(l, void, 0xff00ff00) == 1, "diff fill count");
        check(other.getMainPixel(5, 3) == 0x00ff00, "diff fill");
        check(l.getFingerPrintValue() != other.getFingerPrintValue(), "fingerprint");
        check((l.getAverageColor(1, 1, 3, 2) & 0xffffffff) == 0x996633ff && l.getAverageColor(1, 1, 3, 2) < 0, "average " + "%08x".sprintf(l.getAverageColor(1, 1, 3, 2)));
        check(!l.isBlank(0, 0, 6, 4) && empty.isBlank(0, 0, 2, 2), "blank");
        var v = l.getShrinkVectorOctet(2, 2);
        check(v.length == 16, "shrink vector");
        var sum = Math.octetVectorSum(v, v);
        check(sum[1] == 0 && sum[6] == 0 && sum[0] == sum[2], "vector sum");
        var o = new Layer(w, base); o.setImageSize(3, 1);
        o.fillRect(0, 0, 3, 1, 0x00000000); o.fillRect(0, 0, 1, 1, 0xffc86432);
        o.oozeColor(2);
        check(o.getMainPixel(2, 0) == 0xc86432 && o.getMaskPixel(2, 0) == 0, "ooze");
        o.clearAlpha(0, 0x123456);
        check(o.getMainPixel(1, 0) == 0x123456, "clear alpha");
        var bad = false; try { o.oozeColor(0); } catch(e) { bad = e.message == "Invalid level count."; }
        check(bad, "ooze level");

        l.saveLayerImagePng("savedata/crop.png", %[offs_x:3, offs_y:4]);
        l.saveLayerImageTlg5("savedata/crop.tlg", %[mode:"alpha"]);
        var p = new Layer(w, base); p.loadImages("savedata/crop.png");
        check(p.imageWidth == 6 && p.getMainPixel(2, 2) == 0x336699 && p.getMaskPixel(0, 0) == 0, "png reload");
        var t = new Layer(w, base); t.loadImages("savedata/crop.tlg");
        check(t.imageWidth == 6 && t.getMainPixel(2, 2) == 0x336699 && t.getMaskPixel(2, 2) == 255, "tlg reload");
        var oct = l.saveLayerImagePngOctet(0);
        check(typeof oct == "Octet" && oct.length > 8, "png octet");

        var progress = [], done = [];
        w.onSaveLayerImageProgress = function(h, p, layer, name) { progress.add(name + ":" + p); };
        w.onSaveLayerImageDone = function(h, canceled, layer, name) {
            done.add(name + ":" + canceled + ":" + layer.name);
            if (done.count == 2) {
                check(done.find("savedata/async.png:0:saveLayer:savedata/async.png") >= 0, "png done " + done.join(","));
                check(done.find("savedata/async.tlg:0:saveLayer:savedata/async.tlg") >= 0, "tlg done " + done.join(","));
                check(progress.find("savedata/async.tlg:100") >= 0, "tlg progress " + progress.join(","));
                var a = new Layer(w, base); a.loadImages("savedata/async.tlg");
                check(a.getMainPixel(2, 2) == 0x336699, "async tlg reload");
                Debug.message("layer-save-complete");
            }
        };
        check(w.startSaveLayerImage(l, "savedata/async.png") == 0, "handler 0");
        check(w.startSaveLayerImage(l, "savedata/async.tlg", %[k:"v"]) == 1, "handler 1");
        w.stopSaveLayerImage(w.startSaveLayerImage(l, "savedata/stopped.tlg"));
        w.cancelSaveLayerImage(99);
    "#,
    );
    // Players register the shared archive image formats (TLG among them).
    crysirror_formats_arc::register_images(&mut runtime.assets.decoders).unwrap();
    finish(&mut runtime, "layer-save-complete");
}
