// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Self-authored native storage plugins -> shared engine services -> scoped storage.
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
};
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;
fn fixture(source: &str) -> (tempfile::TempDir, Runtime) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("assets")).unwrap();
    std::fs::write(d.path().join("assets/startup.tjs"), source).unwrap();
    let path = d.path().join("project.json");
    let p=serde_json::from_value(json!({"schema":2,"name":"storage plugins","content_revision":"1","canvas":[32,32],"assets":"assets","clients":[{"name":"native","adapter":"krkr","game":"synthetic-storage","config":{"canvas":[32,32]}}]})).unwrap();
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
        if r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains(marker)
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{}", r.inspect());
        std::thread::yield_now();
    }
}
#[test]
fn save2_old_and_new_arrays_encode_exactly_and_publish_before_resume() {
    let (_dir, mut runtime) = fixture(
        r#"
        var old = ["日本", "text"];
        Plugins.link("savestruct.dll");
        if(Plugins.getStatus("savestruct.dll").kind != "engine_facade") throw new Exception("status");
        old.save2("savedata/user.cfu");
        if(!Storages.isExistentStorage("savedata/user.cfu")) throw new Exception("early resume");
        var fresh = new Array("日本", "next"); fresh.save2("savedata/utf8.cfu", 1, 1);
        var split = new Array(); split.split(",", "a,b"); split.save2("savedata/split.cfu", 1, 1);
        var bad = false; try { ["😀"].save2("savedata/bad.cfu"); } catch(e) {bad=true;}
        if(!bad) throw new Exception("lossy ACP conversion");
        ["up"].save2("../escape.cfu");
        if(!Storages.isExistentStorage("../escape.cfu")) throw new Exception("up-level write vanished");
        bad=false;try{[123].save2("savedata/number.cfu");}catch(e){bad=true;}
        if(!bad)throw new Exception("coercion mismatch");
        Debug.message("storage-save-complete");
    "#,
    );
    finish(&mut runtime, "storage-save-complete");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    assert_eq!(
        storage
            .read(&VfsPath::new(Mount::Save, "user.cfu").unwrap())
            .unwrap(),
        b"\x93\xfa\x96\x7b\r\ntext\r\n"
    );
    assert_eq!(
        storage
            .read(&VfsPath::new(Mount::Save, "utf8.cfu").unwrap())
            .unwrap(),
        "日本\nnext\n".as_bytes()
    );
    assert_eq!(
        storage
            .read(&VfsPath::new(Mount::Save, "split.cfu").unwrap())
            .unwrap(),
        b"a\nb\n"
    );
    assert!(!storage.exists(&VfsPath::new(Mount::Save, "bad.cfu").unwrap()));
    // Up-level names are virtualised into the private overlay, never the host.
    assert_eq!(
        storage.read(&VfsPath::new(Mount::Save, "escape.cfu").unwrap()).unwrap(),
        b"up\r\n"
    );
}
#[test]
fn fstat_metadata_listing_and_virtual_attributes() {
    let (dir, mut runtime) = fixture(
        r#"
        Plugins.link("savestruct.dll");Plugins.link("fstat.dll");
        if(!Storages.isExistentDirectory("empty/"))throw new Exception("empty dir absent");
        if(Storages.isExistentDirectory("missing/"))throw new Exception("phantom directory");
        var items=Storages.dirlist("folder/");if(items.count!=2||items[0]!="child/"||items[1]!="tiny.bin")throw new Exception("dirlist");
        var stat=Storages.fstat("folder/tiny.bin");if(stat.size!=3||stat.mtime.getTime()<=0)throw new Exception("metadata");
        ["saved"].save2("savedata/check.cfu",1,1);
        if(Storages.fstat("savedata/check.cfu").size!=6)throw new Exception("save metadata");
        if(Storages.dirlist("savedata/")[0]!="check.cfu")throw new Exception("save root");
        var fail=false;try{Storages.dirlist("missing/");}catch(e){fail=true;}if(!fail)throw new Exception("missing directory");
        fail=false;try{Storages.fstat("../outside");}catch(e){fail=true;}if(!fail)throw new Exception("metadata escaped");
        var file="folder/tiny.bin", copy="savedata/copy.bin";
        if(!Storages.copyFileNoNormalize(file,copy,1)||Storages.copyFileNoNormalize(file,copy,1))throw "exclusive copy";
        if(Storages.getMD5HashString(file)!="900150983cd24fb0d6963f7d28e17f72")throw "digest";
        if(!Storages.setLastModifiedFileTime(file,1700000000)||Storages.getTime(file).mtime.getTime()!=1700000000000)throw "ROM time";
        if(!Storages.setTime(copy,Storages.getTime(file))||Storages.getLastModifiedFileTime(copy)!=1700000000)throw "copy time";
        if(!Storages.setFileAttributes(file,FILE_ATTRIBUTE_HIDDEN))throw "flags";
        var detail=Storages.dirlistEx("folder/");
        if(detail[0].name!="child"||!(detail[0].attrib&FILE_ATTRIBUTE_DIRECTORY)||!(detail[1].attrib&FILE_ATTRIBUTE_HIDDEN))throw "detail";
        if(!Storages.resetFileAttributes(file,FILE_ATTRIBUTE_HIDDEN)||(Storages.getFileAttributes(file)&FILE_ATTRIBUTE_HIDDEN))throw "reset";
        if(Storages.getDisplayName(file)!="tiny.bin"||Storages.searchPath("tiny.bin","empty;folder")!="file://./folder/tiny.bin")throw "search";
        if(!Storages.changeDirectory("folder/")||Storages.currentPath!="file://./folder/")throw "cwd";
        Debug.message("storage-stat-complete");
    "#,
    );
    std::fs::create_dir_all(dir.path().join("assets/folder/child")).unwrap();
    std::fs::create_dir_all(dir.path().join("assets/empty")).unwrap();
    std::fs::write(dir.path().join("assets/folder/tiny.bin"), b"abc").unwrap();
    let source = dir.path().join("assets/folder/tiny.bin");
    let original = source.metadata().unwrap().modified().unwrap();
    finish(&mut runtime, "storage-stat-complete");
    assert_eq!(source.metadata().unwrap().modified().unwrap(), original);
    assert_eq!(std::fs::read(&source).unwrap(), b"abc");
}

#[test]
fn fstat_copies_and_rotates_files_only_into_the_save_mount() {
    let (dir, mut runtime) = fixture(r#"
        Plugins.link("fstat.dll");
        if(!Storages.copyFile("first.bin","savedata/quick_01.jpg"))throw new Exception("first save copy");
        if(!Storages.copyFile("second.bin","savedata/quick_02.jpg"))throw new Exception("second save copy");
        if(!Storages.copyFile("file://./savedata//quick_01.jpg","file://./savedata//quick_02.jpg",0))throw new Exception("save rotation");
        if(Storages.copyFile("savedata/missing.jpg","savedata/quick_02.jpg"))throw new Exception("missing source");
        if(Storages.copyFile("savedata/quick_01.jpg","second.bin"))throw new Exception("asset write");
        if(Storages.copyFile("savedata/quick_01.jpg","savedata/second.bin"))throw new Exception("asset alias write");
        var fail=false;try{Storages.copyFile("savedata/quick_01.jpg","savedata/../outside");}catch(e){fail=true;}if(!fail)throw new Exception("save path escaped");
        Debug.message("copy-complete");
    "#);
    std::fs::write(dir.path().join("assets/first.bin"), b"first").unwrap();
    std::fs::write(dir.path().join("assets/second.bin"), b"second").unwrap();
    finish(&mut runtime, "copy-complete");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    for name in ["quick_01.jpg", "quick_02.jpg"] {
        let path = VfsPath::new(Mount::Save, name).unwrap();
        assert_eq!(storage.read(&path).unwrap(), b"first");
    }
    assert!(!storage.exists(&VfsPath::new(Mount::Save, "second.bin").unwrap()));
    assert_eq!(std::fs::read(dir.path().join("assets/second.bin")).unwrap(), b"second");
}

#[test]
fn save2_worker_failure_does_not_resume_as_success() {
    let (_dir, mut runtime) = fixture(
        r#"
        Plugins.link("savestruct.dll");
        ["cannot commit"].save2("savedata/blocked/child.cfu");
        Debug.message("unexpected-write-success");
    "#,
    );
    runtime
        .host
        .storage(ClientId(1))
        .unwrap()
        .write_atomic(
            &VfsPath::new(Mount::Save, "blocked").unwrap(),
            b"file instead of directory",
        )
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match runtime.tick(1, InputFrame::default()) {
            Err(e) => {
                assert!(format!("{e:#}").contains("native atomic write failed"), "{e}");
                break;
            }
            Ok(_) => {
                assert!(
                    !runtime.inspect()["sessions"][0]["native"]["log_tail"]
                        .to_string()
                        .contains("unexpected-write-success")
                );
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
        }
    }
}

#[test]
fn explicit_save_alias_does_not_collide_with_installed_savedata_directory() {
    let (dir, mut runtime) = fixture(r#"
        Plugins.link("savestruct.dll");
        var sc = %[speed: 42];
        (Dictionary.saveStruct incontextof sc)("file://./savedata//system.ksd");
        var back = Scripts.evalStorage("savedata/system.ksd");
        if (back.speed != 42) throw new Exception("wrong save mount");
        var denied = false;
        try { (Dictionary.saveStruct incontextof sc)("savedata/startup.tjs"); }
        catch (e) { denied = true; }
        if (!denied) throw new Exception("asset shadow admitted");
        Debug.message("save alias ok");
    "#);
    let folder = dir.path().join("assets/savedata");
    std::fs::create_dir(&folder).unwrap();
    let original = folder.join("system.ksd");
    std::fs::write(&original, b"installed").unwrap();
    finish(&mut runtime, "save alias ok");
    assert_eq!(std::fs::read(original).unwrap(), b"installed");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    assert!(storage.exists(&VfsPath::new(Mount::Save, "system.ksd").unwrap()));
    assert!(!storage.exists(&VfsPath::new(Mount::Save, "startup.tjs").unwrap()));
}

#[test]
fn custom_save_folders_write_into_the_private_overlay_and_reject_asset_aliases() {
    // KAG-style system variables land beside a game-defined save folder
    // (saveDataLocation override). The sandboxed write overlay must accept the
    // relative folder, persist it across the VM boundary, list it, and shadow
    // read-only assets of the same name, while OS paths and traversal stay out.
    let (dir, mut runtime) = fixture(
        r#"
        Plugins.link("savestruct.dll");Plugins.link("fstat.dll");
        var sc = %[speed: 30, full: true];
        (Dictionary.saveStruct incontextof sc)("file://./save//syssc.ksd");
        if(!Storages.isExistentStorage("save/syssc.ksd")) throw new Exception("custom save missing");
        var back = Scripts.evalStorage("save/syssc.ksd");
        if(back.speed != 30) throw new Exception("custom save roundtrip");
        var items = Storages.dirlist("save/");
        if(items.count != 1 || items[0] != "syssc.ksd") throw new Exception("custom save dirlist");
        if(!Storages.createDirectory("save/")) throw new Exception("virtual directory");
        var stat = Storages.fstat("save/syssc.ksd");
        if(stat.size <= 0) throw new Exception("custom save metadata");
        var shadowed = false; try { (Dictionary.saveStruct incontextof sc)("folder/tiny.bin"); } catch(e) { shadowed = true; }
        if(!shadowed) throw new Exception("asset write admitted");
        var listing = Storages.dirlist("folder/");
        if(listing.count != 1 || listing[0] != "tiny.bin") throw new Exception("asset listing");
        (Dictionary.saveStruct incontextof sc)("C:/evil.ksd");
        var drive = Scripts.evalStorage("C:/evil.ksd");
        if(drive.speed != 30) throw new Exception("drive path virtualised roundtrip");
        (Dictionary.saveStruct incontextof sc)("../escape.ksd");
        var escape = Scripts.evalStorage("../escape.ksd");
        if(escape.speed != 30) throw new Exception("up-level name virtualised roundtrip");
        Debug.message("storage-overlay-complete");
    "#,
    );
    std::fs::create_dir_all(dir.path().join("assets/folder")).unwrap();
    std::fs::write(dir.path().join("assets/folder/tiny.bin"), b"abc").unwrap();
    finish(&mut runtime, "storage-overlay-complete");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    assert!(storage.exists(&VfsPath::new(Mount::Save, "save/syssc.ksd").unwrap()));
    assert!(!storage.exists(&VfsPath::new(Mount::Save, "folder/tiny.bin").unwrap()));
    // Absolute and up-level names resolve inside the overlay: no host path
    // is ever written, and the game's own read finds the entry again.
    assert!(storage.exists(&VfsPath::new(Mount::Save, "C_/evil.ksd").unwrap()));
    assert!(storage.exists(&VfsPath::new(Mount::Save, "escape.ksd").unwrap()));
    assert!(storage
        .read(&VfsPath::new(Mount::Save, "absent.ksd").unwrap())
        .is_err());
}

#[test]
fn moving_a_save_to_an_alias_of_itself_preserves_its_bytes() {
    let (_dir, mut runtime) = fixture(
        r#"
        Plugins.link("savestruct.dll"); Plugins.link("fstat.dll");
        ["original"].save2("C:/slot.cfu", 1, 1);
        if (!Storages.moveFile("C:/slot.cfu", "C_/slot.cfu"))
            throw new Exception("existing save alias rejected");
        if (!Storages.isExistentStorage("C:/slot.cfu"))
            throw new Exception("moving to an alias deleted the save");
        if (Storages.moveFile("C:/missing.cfu", "C_/missing.cfu"))
            throw new Exception("moving a missing save reported success");
        ["replace me"].save2("savedata/other.cfu", 1, 1);
        ["move me"].save2("savedata/source.cfu", 1, 1);
        if (!Storages.moveFile("savedata/source.cfu", "savedata/other.cfu"))
            throw new Exception("moving to a distinct path failed");
        if (Storages.isExistentStorage("savedata/source.cfu"))
            throw new Exception("the distinct move left its source behind");
        Debug.message("storage-move-complete");
        "#,
    );
    finish(&mut runtime, "storage-move-complete");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    for (path, bytes) in [
        ("C_/slot.cfu", b"original\n".as_slice()),
        ("other.cfu", b"move me\n".as_slice()),
    ] {
        assert_eq!(
            storage.read(&VfsPath::new(Mount::Save, path).unwrap()).unwrap(),
            bytes
        );
    }
}

#[test]
fn layer_avi_rejects_sparse_overflow_and_publishes_bottom_up_bgra() {
    let (_dir, mut runtime) = fixture(r#"
        Plugins.link("layerExAVI.dll");
        var w = new Window(), root = new Layer(w,null), l = new Layer(w,root);
        l.setImageSize(2,2);
        l.fillRect(0,0,2,1,0xff112233);
        l.fillRect(0,1,2,1,0xff445566);
        l.openAVI("savedata/test.avi", 30);
        var caught=false;
        try { l.recordAVI(4294967295); } catch(e) { caught=true; }
        if (!caught) throw new Exception("sparse frame");
        l.recordAVI(0); l.recordAVI(0); l.closeAVI(); l.closeAVI();
        if (!Storages.isExistentStorage("savedata/test.avi")) throw new Exception("early resume");
        Debug.message("avi-ready");
    "#);
    finish(&mut runtime, "avi-ready");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    let bytes = storage.read(&VfsPath::new(Mount::Save,"test.avi").unwrap()).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    let pos = bytes.windows(8).position(|w| w == b"movi00db").unwrap() + 12;
    assert_eq!(&bytes[pos..pos+4], &[0x66,0x55,0x44,255]);
    assert_eq!(&bytes[pos+8..pos+12], &[0x33,0x22,0x11,255]);
    assert_eq!(&bytes[pos+16..pos+20], b"idx1");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sqlite_statements_callbacks_transactions_and_scoped_files() {
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("sqlite3.dll");
        var db=new Sqlite("savedata/story.db");
        if(!db.begin() || !db.exec("create table lines(id integer primary key, text, extra)"))
            throw new Exception("create "+db.errorMessage);
        if(!db.exec("insert into lines(text) values(?)",["日本語"])||db.lastInsertRowId!=1)throw "insert";
        if(!db.commit())throw new Exception("commit "+db.errorMessage);
        db.begin();db.exec("delete from lines");db.rollback();
        if(db.execValue("select count(*) from lines")!=1)throw "rollback";
        var stmt=new SqliteStatement(db,"select * from lines where id=:id");
        if(stmt.bindAt(1,":id")!=0||stmt.columnCount!=3||!stmt.step())throw "step";
        if(stmt.text!="日本語"||stmt.get("TEXT")!="日本語"||stmt.get(2,42)!=42||stmt.count!=3||stmt.getType(1)!=SqliteStatement.SQLITE_TEXT||stmt.step())throw "columns";
        var read=new Sqlite("savedata/story.db",true);
        if(read.exec("delete from lines")||read.errorCode!=Sqlite.SQLITE_READONLY)throw "readonly";
        global.answer="";
        if(!read.exec("select id,text from lines",void,function(i,s){global.answer=i+s;}))throw "exec";
        if(global.answer!="1日本語")throw "callback";
        if(db.exec("attach database ':memory:' as other")||!db.errorCode)throw "attach";
        if(db.exec("pragma temp_store=FILE"))throw "pragma";
        Debug.message("sqlite-ok");
    "#);
    finish(&mut rt, "sqlite-ok");
    let storage = rt.host.storage(ClientId(1)).unwrap();
    let bytes = storage.read(&VfsPath::new(Mount::Save,"story.db").unwrap()).unwrap();
    assert_eq!(&bytes[..16], b"SQLite format 3\0");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sqlite_read_only_opens_archive_databases_through_storage_search() {
    use crysirror_core::vfs::{MemoryProvider, VfsProvider};
    use std::sync::Arc;
    struct Container(MemoryProvider);
    impl VfsProvider for Container {
        fn kind(&self) -> &'static str {
            "synthetic-container"
        }
        fn container_source(&self) -> Option<&str> {
            Some("data.xp3")
        }
        fn read(&self, p: &str) -> crysirror_core::Result<Vec<u8>> {
            self.0.read(p)
        }
        fn exists(&self, p: &str) -> bool {
            self.0.exists(p)
        }
        fn list(&self) -> crysirror_core::Result<Vec<String>> {
            self.0.list()
        }
    }
    let mut db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("create table words(id integer primary key, word text); insert into words(word) values('archive');").unwrap();
    let image = db.serialize(rusqlite::MAIN_DB).unwrap().to_vec();
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("sqlite3.dll");
        var a=new Sqlite("data.xp3>dict/words.db",true);
        if(a.execValue("select word from words where id=1")!="archive")throw new Exception("archive path "+a.errorMessage);
        if(a.exec("insert into words(word) values('x')")||a.errorCode!=Sqlite.SQLITE_READONLY)throw "readonly";
        Storages.addAutoPath("data.xp3>dict/");
        var b=new Sqlite("words.db",true);
        if(b.execValue("select count(*) from words")!=1)throw "auto path";
        var missing=new Sqlite("absent.db",true);
        if(missing.exec("select 1")||missing.execValue("select 1")!==void||missing.errorCode!=Sqlite.SQLITE_CANTOPEN
            ||missing.errorMessage!="unable to open database file"||missing.lastInsertRowId!=0)throw "missing";
        var junk=new Sqlite("data.xp3>dict/junk.db",true);
        if(junk.exec("select * from sqlite_master")||junk.errorCode!=Sqlite.SQLITE_NOTADB)throw "not a database";
        Debug.message("xp3-vfs-ok");
    "#);
    let mut provider = MemoryProvider::new();
    provider.insert("dict/words.db", image).unwrap();
    provider.insert("dict/junk.db", vec![7; 2048]).unwrap();
    rt.mount_provider(ClientId(1), "container", Arc::new(Container(provider))).unwrap();
    finish(&mut rt, "xp3-vfs-ok");
}

#[test]
fn krwic_saves_single_frame_gif_and_tiff_through_the_overlay() {
    let (_dir, mut rt) = fixture(r#"
        var w = new Window(), l = new Layer(w,null);
        l.setImageSize(3,2); l.fillRect(0,0,3,2,0xff113355);
        Plugins.link("krwic.dll");
        Plugins.link("krglhwebp.dll");
        l.saveLayerImage("savedata/photo.webp",".WebP");
        l.saveLayerImage("savedata/low.webp","webp",%["quality"=>32, "method"=>0]);
        l.saveLayerImage("savedata/test.webp","webp",%["lossless"=>1]);
        l.saveLayerImage("savedata/test.gif","gif");
        l.saveLayerImage("savedata/test.tiff",".tiff");
        Debug.message("wic-ok");
    "#);
    finish(&mut rt, "wic-ok");
    let storage = rt.host.storage(ClientId(1)).unwrap();
    for name in ["photo.webp","low.webp"] {
        let bytes=storage.read(&VfsPath::new(Mount::Save,name).unwrap()).unwrap();
        assert!(bytes.windows(4).any(|w|w==b"VP8 "));
        let image=image::load_from_memory_with_format(&bytes,image::ImageFormat::WebP).unwrap();
        assert_eq!((image.width(),image.height()),(3,2));
    }
    for (name,format) in [("test.webp",image::ImageFormat::WebP),("test.gif",image::ImageFormat::Gif),("test.tiff",image::ImageFormat::Tiff)] {
        let bytes=storage.read(&VfsPath::new(Mount::Save,name).unwrap()).unwrap();
        let image=image::load_from_memory_with_format(&bytes,format).unwrap().to_rgba8();
        assert_eq!(image.dimensions(),(3,2));
        assert_eq!(image.get_pixel(1,1).0,[17,51,85,255]);
    }
}

#[test]
fn video_encoder_records_layer_frames_at_the_requested_time_base() {
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("videoEncoder.dll");
        var w=new Window(),l=new Layer(w,null),encoder=new videoEncoder();
        encoder.videoWidth=32;encoder.videoHeight=16;
        encoder.videoTimeScale=2;encoder.videoTimeRate=0;
        if(encoder.open("savedata/no.wmv"))throw "zero fps";
        encoder.videoTimeRate=50;
        if(!encoder.open("savedata/test.wmv"))throw "open";
        var caught=false;try{encoder.encodeVideoSample(l);}catch(e){caught=true;}
        if(!caught)throw "accepted mismatched layer";
        l.setImageSize(32,16);
        l.fillRect(0,0,32,16,0xffff0000);encoder.encodeVideoSample(l);
        l.fillRect(0,0,32,16,0xff0000ff);encoder.encodeVideoSample(l);
        encoder.close();
        if(!Storages.isExistentStorage("savedata/test.wmv"))throw "early resume";
        Debug.message("wmv-ready");
    "#);
    finish(&mut rt, "wmv-ready");
    let storage=rt.host.storage(ClientId(1)).unwrap();
    let bytes=storage.read(&VfsPath::new(Mount::Save,"test.wmv").unwrap()).unwrap();
    assert!(bytes.windows(4).any(|w| w == b"WMV3"));
    let mut pts=Vec::new();
    crysirror_video::asf::decode_video(std::io::Cursor::new(bytes),||false,|f|{
        assert_eq!((f.width,f.height),(32,16));
        let channel=if pts.is_empty(){0}else{2};
        assert!(f.rgba[channel]>240 && f.rgba[2-channel]<10);
        pts.push(f.pts_ms);
        Ok(true)
    }).unwrap();
    assert_eq!(pts,[0,40]);
}

#[test]
fn layer_ex_avi_wav_records_one_raw_pcm_interval_only_with_owner_input() {
    let script = r#"
        Plugins.link("layerExAVI.dll");
        var w=new Window(), l=new Layer(w,null);
        var denied=false;
        try{l.openWAV("savedata/input.pcm",1,8000,8,10);}catch(e){denied=true;}
        if(denied)Debug.message("no-device");
        else{
            l.startWAV();
            global.timer=new Timer(function(){
                global.timer.enabled=false;
                global.l.stopWAV();global.l.closeWAV();global.l.closeWAV();
                Debug.message("capture-closed");
            },"");
            timer.interval=25;timer.enabled=true;
        }
    "#;
    let (_dir,mut denied)=fixture(script);
    finish(&mut denied,"no-device");
    let (_dir,mut r)=fixture(script);
    let source=crysirror_audio::capture::ReplayCapture::new(vec![[0.;2];256],8000).unwrap();
    r.host.grant_audio_capture(ClientId(1),std::sync::Arc::new(source)).unwrap();
    finish(&mut r,"capture-closed");
    let path=VfsPath::new(Mount::Save,"input.pcm").unwrap();
    for _ in 0..1000 {
        if let Ok(bytes)=r.host.storage(ClientId(1)).unwrap().read(&path){
            assert_eq!(bytes,vec![128;80]);return;
        }
        r.tick(1,InputFrame::default()).unwrap();
        std::thread::yield_now();
    }
    panic!("PCM capture missing");
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn sqlite_thread_dispatches_rows_progress_and_rolls_back_cancelled_batches(){
    let (_d,mut rt)=fixture(r#"
        Plugins.link("sqlite3.dll");
        var w=new Window(), db=new Sqlite(":memory:");
        db.exec("create table t(x integer unique)");
        var worker=new SqliteThread(w,db), stage=0, steps=[];
        worker.progressUpdateCount=1;
        worker.onProgress=function(n){global.steps.add(n);};
        worker.onStateChange=function(s){
            var t=global.worker;
            if(s!=SqliteThread.DONE)return;
            if(global.stage==0){
                if(t.errorCode!=Sqlite.SQLITE_DONE||global.steps[0]!=1)throw "update";
                global.stage=1;t.select("select x from t where x > ? order by x",[1]);
            }else if(global.stage==1){
                if(t.selectResult.count!=2||t.selectResult[1][0]!=3)throw "select";
                global.stage=2;t.update("insert into t values(?)",[[4],[5]]);t.abort();
            }else if(global.stage==2){
                if(t.errorCode!=Sqlite.SQLITE_ABORT||global.db.execValue("select count(*) from t")!=3)throw "cancel";
                global.stage=3;t.update("insert into t values(?)",[[4],[1]]);
            }else{
                if(t.errorCode!=Sqlite.SQLITE_CONSTRAINT||global.db.execValue("select count(*) from t")!=3)throw "rollback";
                Debug.message("thread-complete");
            }
        };
        if(!worker.update("insert into t values(?)",[[1],[2],[3]]))throw "start";
    "#);
    finish(&mut rt,"thread-complete");
}

#[test]
fn tft_save_sorted_callback_and_metric_edit_preserve_coverage() {
    let (_d,mut rt)=fixture(r#"
        Plugins.link("tftSave.dll");
        var path="savedata/test.tft", codes=[66,65], out=[], seen=0;
        System.savePreRenderedFont(path,codes,function(ch){
            return %["blackbox_x"=>3,"blackbox_y"=>1,"origin_x"=>-1,"origin_y"=>2,
                     "inc_x"=>5,"inc_y"=>0,"inc"=>4,"image"=><% 00 20 40 %>];
        });
        if(codes[0]!=65) throw new Exception("sort");
        System.modifyPreRenderedFont(path,function(ch,info){
            info.inc=8; info.blackbox_x=1; return ch==65;
        });
        System.loadPreRenderedFont(path,out,function(ch,info){
            if(info.inc!=(ch==65?8:4) || info.origin_x!=-1 || info.blackbox_x!=3 ||
               info.image[1]!=32 || info.image[2]!=64) throw new Exception("metrics or pixels");
            seen++;
        });
        if(out[1]!=66 || seen!=2) throw new Exception("index");
        Debug.message("tft-ok");
    "#);
    finish(&mut rt,"tft-ok");
}

#[test]
fn packinone_temporary_files_follow_the_owner() {
    let (dir, mut runtime) = fixture(r#"
        Plugins.link("PackinOne.dll");
        var t=new TemporaryFiles(), a=Storages.getTemporaryName(), b=Storages.getTemporaryName();
        if(a==b || t.entry(a) || t.entry("asset.bin"))throw "scope";
        if(!Storages.createDirectory(b+"/"))throw "mkdir";
        Storages.exportFile("asset.bin",a);
        if(!Storages.truncateFile(a,5)||Storages.fstat(a).size!=5)throw "truncate";
        if(!t.entryFolder(b+"/")||!t.entry(a)||t.entryFolder(a))throw "entry";
        invalidate t;
        if(Storages.isExistentStorage(a)||Storages.isExistentDirectory(b+"/"))throw "cleanup";
        Debug.message("temp-complete");
    "#);
    std::fs::write(dir.path().join("assets/asset.bin"), b"abc").unwrap();
    finish(&mut runtime, "temp-complete");
}

#[test]
fn typed_expressions_and_files_share_one_writer() {
    let (_dir, mut runtime) = fixture(r#"
        var a = [3,"x"];
        Plugins.link("savestruct.dll");
        var d = %["z"=>a,"a"=>null];
        if(a.toStructString()!='[int 3,"x"]') throw "array spelling";
        if((Dictionary.toStructString incontextof d)(1,ssoSort)!='%["a"=>null,\n"z"=>[int 3,"x"]]') throw "sorted keys";
        if(Scripts.toStructString(a,0,ssoIndent|ssoConst)!='(const)[\r\n 3,\r\n "x"\r\n]') throw "indent";
        a.saveStruct2("savedata/array.txt",1,1);
        (Dictionary.saveStruct2 incontextof d)("savedata/dict.txt",1,1,ssoSort);
        a.add(a);
        var failed=false;try{a.saveStruct2("savedata/array.txt");}catch(e){failed=true;}
        if(!failed) throw "cycle";
        Debug.message("typed-save-complete");
    "#);
    finish(&mut runtime,"typed-save-complete");
    let storage = runtime.host.storage(ClientId(1)).unwrap();
    for (name, expected) in [
        ("array.txt", "[int 3,\"x\"]"),
        ("dict.txt", "%[\"a\"=>null,\n\"z\"=>[int 3,\"x\"]]"),
    ] {
        assert_eq!(storage.read(&VfsPath::new(Mount::Save,name).unwrap()).unwrap(),expected.as_bytes());
    }
}
