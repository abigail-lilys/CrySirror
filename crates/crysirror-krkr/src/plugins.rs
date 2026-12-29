// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Native module registration, never an OS DLL loader. A registration-only
//! shell has no native exports and cannot masquerade as an implemented API.
use crate::natives::{Rt, methods, string, unsupported};
use crysirror_tjs2::{Result, TjsError, runtime::Variant};

pub fn canonical(name: &str) -> Result<String> {
    let name = name.replace('\\', "/");
    let name = name
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.is_empty() || name.len() > 128 || name.contains('\0') {
        return Err(TjsError::runtime("invalid native plugin name"));
    }
    // TPM is the native autoload extension for the same plugin module.
    Ok(match name.strip_suffix(".tpm") {
        Some(stem) => format!("{stem}.dll"),
        None => name,
    })
}

type Install = fn(&mut Rt, &str) -> Result<()>;

/// One built-in plug-in interface: its canonical DLL name, the members it
/// installs on first link and the shared capability those members map onto.
struct Facade {
    name: &'static str,
    install: Option<Install>,
    capability: &'static str,
}

macro_rules! facade {
    ($name:literal, $cap:literal) => {
        Facade { name: $name, install: None, capability: $cap }
    };
    ($name:literal, $cap:literal, $f:expr) => {
        Facade { name: $name, install: Some($f), capability: $cap }
    };
}

const FACADES: &[Facade] = &[
    // The text stream already supplies UTF-8 detection on every platform.
    facade!("utf8hack.dll", "Shared text stream UTF-8 detection with Shift_JIS fallback"),
    facade!("onigruma.dll", "Extended TJS RegExp captures, replacements and splits", crate::regex_plugin::install),
    facade!("oniguruma.dll", "Extended TJS RegExp captures, replacements and splits", crate::regex_plugin::install),
    facade!("xpressive.dll", "Extended TJS RegExp captures, replacements and splits", crate::regex_plugin::install),
    facade!("krrlicht.dll", "Irrlicht image, texture, OBJ and MD2 scenes, animators and layer devices", crate::irrlicht::install),
    facade!("magick++.dll", "MagickPP drawable lists and layer and file image editing", crate::magick::install),
    facade!("magickpp.dll", "MagickPP drawable lists and layer and file image editing", crate::magick::install),
    facade!("krkrpocket.dll", "PocketUI source and bytecode overlays with worker channels and Canvas", crate::pocket::install),
    facade!("base64.dll", "Base64 file conversion over scoped storage", crate::classic_plugins::install),
    facade!("encode.dll", "Shift_JIS, UTF-8 and EUC-JP octet conversion", crate::classic_plugins::install),
    facade!("qrcode.dll", "Layer.drawQRCode over shared QR rasterization", crate::classic_plugins::install),
    facade!("imgsav.dll", "saveLayerImage over shared BMP output", crate::classic_plugins::install),
    facade!("imagesaver.dll", "saveLayerImage over shared BMP output", crate::classic_plugins::install),
    facade!("registory.dll", "Client-local System registry overlay", crate::classic_plugins::install),
    facade!("registry.dll", "Client-local System registry overlay", crate::classic_plugins::install),
    facade!("getabout.dll", "System.getAboutString", crate::classic_plugins::install),
    facade!("adjustmoni.dll", "AdjustMoni on the client display", crate::classic_plugins::install),
    facade!("wsh.dll", "Scripts.execWSH/execStorageWSH for JScript, VBScript, RubyScript and scalar PerlScript subsets", crate::classic_plugins::install),
    facade!("wmrdump.dll", "Window message log", crate::classic_plugins::install),
    facade!("tasktray.dll", "Per-window hints and engine notifications", crate::classic_plugins::install),
    facade!("htmlhelp.dll", "Help topics from CHM and HTML storage", crate::classic_plugins::install),
    facade!("savestruct.dll", "builtin structured serializers", |rt, _| { crate::storage_plugins::install_save_struct(rt); Ok(()) }),
    facade!("fstat.dll", "client-scoped storage metadata", |rt, _| { crate::storage_plugins::install_fstat(rt); Ok(()) }),
    // MenuItem is built in for the KRKR2 native profile. KRKRZ's menu.dll
    // names the same semantic adapter onto the engine MenuSpec service.
    facade!("menu.dll", "UI.MenuSpec"),
    facade!("kagparser.dll", "native KAG scenario VM", |rt, _| { crate::kag::install(rt); Ok(()) }),
    facade!("layerexraster.dll", "shared clipped sine row copy with forward overlap", |rt, _| { crate::image_api::install_raster(rt); Ok(()) }),
    facade!("clipboardex.dll", "Clipboard formats with per-client TJS and layer snapshots", |rt,_|crate::clipboard::extend(rt)),
    facade!("clipboardexfixastext.dll", "Clipboard.asText over Unicode presenter text"),
    #[cfg(all(feature="flash",not(target_arch="wasm32")))]
    facade!("krflash.dll", "SWF VideoOverlay through the shared Ruffle worker", |_,_|Ok(())),
    #[cfg(all(feature="flash",not(target_arch="wasm32")))]
    facade!("flashplayer.dll", "FlashPlayer through a scoped Ruffle worker", |rt,_|{crate::flash_player::install(rt);Ok(())}),
    #[cfg(all(feature="flash",not(target_arch="wasm32")))]
    facade!("gameswf.dll", "SWFMovie and Layer.drawSWF on a script-clocked Ruffle worker", |rt,_|{crate::flash_player::install_gameswf(rt);Ok(())}),
    facade!("json.dll", "shared structured_text (bounded Japanese JSON profile)", |rt, _| { crate::json_plugin::install(rt); Ok(()) }),
    facade!("layerexdraw.dll", "GDI+ paths, pens, brushes, text and images over the shared vector scene", |rt, _| { crate::draw_plugin::install(rt); Ok(()) }),
    facade!("layerexvector.dll", "ThorVG-style GdiPlus classes over the shared vector scene", |rt, _| { crate::draw_plugin::install_vector(rt); Ok(()) }),
    facade!("layerexgdiplus.dll", "Layer.Pen/Brush/Font immediate draws over the shared vector scene", |rt, _| { crate::draw_plugin::install_gdiplus(rt); Ok(()) }),
    facade!("layerexperspective.dll", "Layer.perspectiveCopy over the shared PerspectiveCopy image pair", |rt, _| { crate::layer_ex::install_perspective(rt); Ok(()) }),
    facade!("layerexagg.dll", "AGGPrimitive SVG (AGG 2.3 subset) over the shared vector scene", |rt, _| { crate::draw_plugin::install_agg(rt); Ok(()) }),
    // layerExCairo attaches its native instance to Layer and registers no
    // TJS members (NCB_ATTACH_CLASS_WITH_HOOK with an empty body).
    facade!("layerexcairo.dll", "no script members"),
    // krmovie.dll is VideoOverlay's decoder module and exports no TJS
    // members; the core VideoOverlay class maps onto engine video.
    facade!("krmovie.dll", "VideoOverlay decoder module (engine video service)"),
    // Format-only plug-in. WebP loading already uses the shared image decoder.
    facade!("krwic.dll", "GIF, ICO and TIFF decoding and single-frame GIF/TIFF saves via crysirror-image"),
    facade!("krglhwebp.dll", "shared WebP decoding and lossy or lossless save"),
    facade!("alphamovie.dll", "AlphaMovie (AJPM) through the shared media service", |rt, _| { crate::alpha_movie::install(rt); Ok(()) }),
    facade!("layereximage.dll", "shared ImageEffect CxImage colour/noise/blur profile", |rt, _| { crate::image_api::install_ex_image(rt); Ok(()) }),
    facade!("layerexbtoa.dll", "clipAlphaRect via shared AlphaClipRect and Canvas preparation"),
    // Both Layer methods are installed by the native class itself.
    facade!("shrinkcopy.dll", "Layer.shrinkCopy and shrinkCopyFast over shared image reduction"),
    facade!("layerexmovie.dll", "RGB and side-by-side alpha layer movies through shared Media metadata/frame/loop services", |rt, _| { crate::layer_movie::install(rt); Ok(()) }),
    // krdstheora registers .ogg/.ogv as a DirectShow codec of VideoOverlay
    // and exports no TJS members; Ogg Theora decodes in crysirror-video.
    facade!("krdstheora.dll", "VideoOverlay Ogg Theora codec (crysirror-video theora)"),
    facade!("layerexavi.dll", "DIB, MJPEG and WMV3 AVI recording through crysirror-video and the savedata overlay", |rt, _| { crate::record_plugins::install_layer_ex_avi(rt); Ok(()) }),
    facade!("videoencoder.dll", "videoEncoder with an asynchronous WMV3/ASF writer", |rt, _| { crate::record_plugins::install_video_encoder(rt); Ok(()) }),
    facade!("kagparserex.dll", "native KAG scenario VM, KAGParserEx taglist, parameter macros and semicolon continuations", |rt, _| { crate::kag::install_ex(rt); Ok(()) }),
    facade!("kagparserexb.dll", "native KAG scenario VM, Exb multiline and parameter macro profile", |rt, _| { crate::kag::install_exb(rt); Ok(()) }),
    facade!("extkagparser.dll", "native ExtKAGParser VM while/local dictionary/multiline/parameter macro profile", |rt, _| { crate::kag::install_ext(rt); Ok(()) }),
    facade!("kropus.dll", "shared worker decoder registry, immutable audio resources, exact seek and common channel mixer", crate::audio_plugin::link),
    facade!("wuvorbis.dll", "shared worker decoder registry, immutable audio resources, exact seek and common channel mixer", crate::audio_plugin::link),
    facade!("wutcwf.dll", "shared block-streaming TCWF0 decoder", crate::audio_plugin::link),
    facade!("wumsadp.dll", "shared worker decoder registry, immutable audio resources, exact seek and common channel mixer", crate::audio_plugin::link),
    facade!("fftgraph.dll", "shared spectrum graph raster over decoded source PCM", |rt, _| { crate::fftgraph::install(rt); Ok(()) }),
    facade!("textrender.dll", "shared crysirror_text::markup layout", |rt, _| { crate::text_render_plugin::install(rt); Ok(()) }),
    facade!("motionplayer.dll", "shared M2 motion workers, immutable textures and dynamic PuppetFrame"),
    facade!("emoteplayer.dll", "shared M2 motion workers, immutable textures and dynamic PuppetFrame"),
    facade!("motionplayer_nod3d.dll", "shared M2 motion workers, immutable textures and dynamic PuppetFrame"),
    facade!("csvparser.dll", "shared crysirror_runtime::csv reader", |rt, _| crate::csv_plugin::install(rt)),
    facade!("lineparser.dll", "shared crysirror_resource::text_stream::LineCursor", |rt, _| { crate::line_plugin::install(rt); Ok(()) }),
    facade!("dirlist.dll", "getDirList through shared client-scoped directory metadata/listing", |rt, _| { crate::storage_plugins::install_dirlist(rt); Ok(()) }),
    facade!("varfile.dll", "dynamic global octet namespace through portable storage media and shared image decoding", |rt, _| crate::varfile_plugin::install(rt)),
    facade!("psbfile.dll", "PSBFile values, read-only psb:// storage and shared image decoding", |rt, _| crate::psbfile_plugin::install(rt)),
    facade!("toml.dll", "Scripts.tomlDecodeFromStorage via shared structured_text TOML", |rt, _| { crate::json_plugin::install_toml(rt); Ok(()) }),
    // msdfrender.dll: scripts feature-detect its members
    // (`typeof Layer.makeGlyphSDF == "Object"`) and switch PreRenderFontEx
    // to the SDF glyph path when they exist.
    facade!("msdfrender.dll", "Layer glyph bitmaps from rendered layers (SDF/MSDF contrast, province glyph compositing, font ascent)", |rt, _| { crate::msdf_plugin::install(rt); Ok(()) }),
    facade!("scriptsex.dll", "Scripts reflection/struct helpers", |rt, _| crate::plugin_ports::scripts_ex::install_scripts_ex(rt)),
    facade!("addfont.dll", "System.addFont asynchronous shared client font registration, portable outline measurement and rendering", |rt, _| { crate::natives::install_add_font(rt); Ok(()) }),
    facade!("krkrlive2d.dll", "Cubism models, motions and capture through shared puppets", |rt, _| {crate::visual_plugins::live::install(rt); Ok(())}),
    facade!("krkreffekseer.dll", "Effekseer devices, assets and particle players", |rt, _| {crate::visual_plugins::efk::install(rt); Ok(())}),
    #[cfg(not(target_arch="wasm32"))]
    facade!("clipfile.dll", "CLIP Studio documents and metadata edits", |rt, _| crate::visual_plugins::clip::install(rt)),
    facade!("krkr_richtext.dll", "RichText layout/atlas classes, Layer rich text drawing and RichTextRender through shared rich text", |rt, _| { crate::richtext_plugin::install(rt); Ok(()) }),
    facade!("krkrlivliv.dll", "LivLiv layered puppets and capture", |rt, _| {crate::visual_plugins::livliv::install(rt); Ok(())}),
    facade!("krkrthreepp.dll", "Primitive scene graph and depth-tested offscreen rendering", |rt, _| {crate::visual_plugins::three::install(rt); Ok(())}),
    facade!("krkrgles.dll", "Offscreen layer and texture capture through shared image workers", |rt, _| {crate::gles::install(rt); Ok(())}),
    facade!("resourcerw.dll", "PE resource snapshots and bounded data-only edits", |rt, _| {crate::resource_rw::install(rt); Ok(())}),
    facade!("tftsave.dll", "TFT glyph export, lookup and metric edits", |rt, _| crate::tft_save::install(rt)),
    facade!("messenger.dll", "Managed Window user messages and copy-data events", |rt, _| crate::messenger::install(rt)),
    facade!("msgreceiver.dll", "Managed Window copy-data registration", |rt, _| {crate::messenger::install_receiver(rt); Ok(())}),
    facade!("windowexprogress.dll", "Window progress and cancellation through host widgets", |rt, _| crate::progress::install(rt)),
    facade!("windowex.dll", "windowEx virtual-window profile", |rt, _| { crate::plugin_ports::window_ex::install(rt); Ok(()) }),
    facade!("win32dialog.dll", "WIN32Dialog template/state profile", |rt, _| { crate::plugin_ports::win32_dialog::install(rt); Ok(()) }),
    // Transition providers: no TJS members; beginTransition validates
    // the requested method and rejects unimplemented ones.
    // Transition providers: wave/mosaic/turn/rotate*/ripple (extrans) and
    // scanline/rgbfade/spin/zoomfade (extNagano) are shared scanline
    // programs selected by Layer.beginTransition once the plug-in is linked.
    facade!("extrans.dll", "shared scanline transition programs"),
    facade!("extnagano.dll", "shared scanline transition programs and zoomfade"),
    // Resource-only: GetOptionDesc descriptors. The chosen values reach the
    // game as `-name=value` options from `<exe>.cf` / `<datapath>/<exe>.cfu`.
    facade!("kagexopt.dll", "option descriptors; values through the .cf/.cfu argument stock"),
    facade!("wuopus.dll", "shared worker decoder registry, immutable audio resources, exact seek and common channel mixer", crate::audio_plugin::link),
    facade!("getlangname.dll", "System.getCurrentUILangName / getCurrentLocaleName from the configured user locale", |rt, _| { crate::system_plugins::install_lang_name(rt); Ok(()) }),
    facade!("lzfs.dll", "lzfs storage media: engine search with shared LZ4 frame passthrough", |rt, _| crate::wrapper_plugins::install_lzfs(rt)),
    facade!("yuzuex.dll", "ProxyStorageMap and the proxy storage media over the engine search", |rt, _| crate::wrapper_plugins::install_yuzuex(rt)),
    facade!("getsample.dll", "WaveSoundBuffer sample windows from the shared source-PCM service", |rt, _| { crate::get_sample::install(rt); Ok(()) }),
    facade!("k2compat.dll", "Window.TouchMouse pointer forwarding and a virtual ModelessOwnerWindow", |rt, _| { crate::plugin_ports::k2compat::install(rt); Ok(()) }),
    facade!("dmmcloud.dll", "DMMCloud without a DMM GAME PLAYER bridge (IPC answers false)", |rt, _| { crate::offline_plugins::install_dmmcloud(rt); Ok(()) }),
    facade!("krkrsteam.dll", "Steam static class for a game not started by Steam", |rt, _| { crate::offline_plugins::install_steam(rt); Ok(()) }),
    facade!("drawdevice.dll", "PluggedDrawDevice through shared retained layers", |rt, _| { crate::offline_plugins::install_draw_device(rt, "PluggedDrawDevice"); Ok(()) }),
    facade!("drawdeviced3d.dll", "DrawDeviceD3D through shared retained layers", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DrawDeviceD3D"); Ok(()) }),
    facade!("drawdevicez_d3d9.dll", "DrawDeviceZ through shared retained layers", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DrawDeviceZ"); Ok(()) }),
    facade!("drawdevicez.dll", "DrawDeviceZ through shared retained layers", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DrawDeviceZ"); Ok(()) }),
    facade!("ogre.dll", "OgreDrawDevice through shared retained layers", |rt, _| { crate::offline_plugins::install_draw_device(rt, "OgreDrawDevice"); Ok(()) }),
    facade!("drawdeviced2d.dll", "DrawDeviceD2D as the shared retained-layer presentation device", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DrawDeviceD2D"); Ok(()) }),
    facade!("drawdeviced2dm.dll", "DrawDeviceD2D as the shared retained-layer presentation device", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DrawDeviceD2D"); Ok(()) }),
    facade!("drawdeviced2dv2.dll", "DrawDeviceD2D as the shared retained-layer presentation device", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DrawDeviceD2D"); Ok(()) }),
    facade!("drawdeviceforsteam.dll", "DrawDeviceForSteam as the shared retained-layer presentation device", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DrawDeviceForSteam"); Ok(()) }),
    facade!("steamdrawdevice.dll", "DualDrawDevice_2/_Z as the shared retained-layer presentation device", |rt, _| { crate::offline_plugins::install_draw_device(rt, "DualDrawDevice_2"); crate::offline_plugins::install_draw_device(rt, "DualDrawDevice_Z"); Ok(()) }),
    facade!("oleclass.dll", "Portable OLE class factories", |rt, _| crate::ole::install(rt)),
    facade!("win32ole.dll", "Portable WIN32OLE ProgIDs and offline ActiveX", |rt, _| { crate::offline_plugins::install_win32ole(rt); Ok(()) }),
    facade!("wfbasiceffect.dll", "WaveSoundBuffer.DelayEffect/StkFreeVerb/GraphicEqualizer as shared crysirror_audio::wave_filters stages", |rt, _| crate::wf_plugins::install_basic(rt)),
    facade!("wftypicaldsp.dll", "WaveSoundBuffer.WaveDSPFilter as shared crysirror_audio::iir_design cascades", |rt, _| crate::wf_plugins::install_dsp(rt)),
    facade!("layerstwcopy.dll", "Layer.stitchWrappedCopy over the shared StitchWrappedCopy image pair", |rt, _| { crate::layer_ex::install_stw_copy(rt); Ok(()) }),
    facade!("gamepad.dll", "GamepadPort and Gamepad device samples, press counters and vibration", |rt, _| { crate::offline_plugins::install_gamepad(rt); Ok(()) }),
    facade!("wumultitrack.dll", ".mtrk/.mchx multi-track music over the shared multi-track voice; mask, delayed mask, rebind and gain-callback members", |rt, _| crate::multitrack::install(rt)),
    facade!("glitcheffect.dll", "Layer.glitchCopy/doGlitch over the shared GlitchCopy image pair; glitch/fadeglitch/loopglitch transitions", |rt, _| { crate::layer_ex::install_glitch(rt); Ok(()) }),
    facade!("wvdecoder.dll", "WaveSoundData.F32/S16 sample buffers through the shared audio resource and source-sample services", |rt, _| { crate::wv_decoder::install(rt); Ok(()) }),
    facade!("packinone.dll", "bundled layer/system/storage members, fstat directory queries and the SliceLayer class", |rt, _| {
        crate::storage_plugins::install_fstat(rt);
        crate::system_ex::install_plugin(rt);
        crate::system_ex::install_slice_layer(rt)
    }),
    facade!("binarystream.dll", "BinaryStream over the storage service: whole-file atomic commits, shared zlib/Adler-32/MD5", |rt, _| { crate::binary_stream::install(rt); Ok(()) }),
    facade!("memfile.dll", "mem://./ client-owned in-memory storage tree through portable storage media", |rt, _| crate::memfile_plugin::install(rt)),
    facade!("minizip.dll", "Zip/Unzip and read-only zip:// media over the shared crysirror_resource::zip reader/writer", |rt, _| crate::minizip_plugin::install(rt)),
    facade!("layerexareaaverage.dll", "Layer.stretchCopyAA over the shared StretchCopyAa image pair", |rt, _| { crate::layer_ex::install_area_average(rt); Ok(()) }),
    facade!("layerexlongexposure.dll", "Layer exposure accumulation over the shared crysirror_image::exposure sums", |rt, _| { crate::layer_ex::install_long_exposure(rt); Ok(()) }),
    facade!("expat.dll", "XMLParser over the shared expat-shaped crysirror_resource::xml_sax events", |rt, _| { crate::expat_plugin::install(rt); Ok(()) }),
    facade!("fpslimit.dll", "System.fpslimit gating the start of each event-loop pass", |rt, _| { crate::host_plugins::install_fps_limit(rt); Ok(()) }),
    facade!("stdio.dll", "System stdout/stderr into the engine log; no console input", |rt, _| { crate::host_plugins::install_stdio(rt); Ok(()) }),
    facade!("console.dll", "No parent console: logs the native attach failure", |rt, _| { crate::host_plugins::install_console(rt); Ok(()) }),
    facade!("shellexecute.dll", "Window/System program launches declined with native failure values", |rt, _| { crate::host_plugins::install_shell_execute(rt); Ok(()) }),
    facade!("process.dll", "Process launches declined with native failure values", |rt, _| { crate::host_plugins::install_process(rt); Ok(()) }),
    facade!("layerexsave.dll", "Layer analyses, PNG/TLG5 writers and asynchronous Window saves over shared layer_save code", |rt, _| { crate::layer_ex_save::install(rt); Ok(()) }),
    facade!("sigcheck.dll", "Window signature checks on engine workers over the shared RSA-PSS/SHA-256 verifier", |rt, _| { crate::sigcheck_plugin::install(rt); Ok(()) }),
    facade!("systemex.dll", "System environment/URL/registry/known-folder members over per-client overlays and the save capability root", |rt, _| { crate::system_ex::install_plugin(rt); Ok(()) }),
    facade!("psd.dll", "PSD class and psd:// layer media over the shared crysirror_image::psd decoder", |rt, _| crate::psd_plugin::install(rt)),
    facade!("psdfile.dll", "PSD class and psd:// layer media over the shared crysirror_image::psd decoder", |rt, _| crate::psd_plugin::install(rt)),
    #[cfg(not(target_arch = "wasm32"))]
    facade!("sqlite3.dll", "Sqlite and SqliteStatement on scoped databases", |rt, _| { crate::sqlite_plugin::install(rt); Ok(()) }),
    facade!("javascript.dll", "Scripts.execJS and execStorageJS via per-session Boa", |rt, _| crate::script_plugins::javascript(rt)),
    facade!("squirrel.dll", "Scripts SQ execution through crysirror-squirrel", |rt, _| crate::script_plugins::squirrel(rt)),
    facade!("httpserv.dll", "SimpleHTTPServer over a host-granted loopback port", |rt, _| { crate::httpserv::install(rt); Ok(()) }),
    facade!("xmlhttprequest.dll", "XMLHttpRequest with explicit callback dispatch over authorized HTTP", |rt, _| { crate::http_plugin::xhr::install(rt); Ok(()) }),
    facade!("httprequest.dll", "HttpRequest over the engine's owner-authorized HTTP service", |rt, _| { crate::http_plugin::install(rt); Ok(()) }),
    facade!("kaichotrans.dll", "shared GPU subtree byte-domain blur and grayscale/blur/negative rule dim transitions"),
];

/// Whether `name` (canonical) is a built-in interface, never a plain shell.
pub(crate) fn is_facade(name: &str) -> bool {
    facade(name).is_some()
}

fn facade(name: &str) -> Option<&'static Facade> {
    FACADES.iter().find(|f| f.name == name)
}

fn kind(rt: &Rt, name: &str) -> Option<&'static str> {
    if facade(name).is_some() {
        Some("engine_facade")
    } else if crate::surfaces::known(name) {
        Some("known_surface")
    } else if rt.host().plugin_shells.contains(name) {
        Some("registration_only")
    } else {
        None
    }
}

pub fn install(rt: &mut Rt, plugins: crysirror_tjs2::runtime::ObjectHandle) {
    methods(
        rt,
        plugins,
        &[
            ("finalize", |_, _, _| Ok(Variant::Void)), // Original native base has an empty finalizer.
            ("link", |rt, _, args| {
                let name = canonical(&string(&args, 0, "Plugins.link")?)?;
                if kind(rt, &name).is_none() {
                    return Err(unsupported(
                        &format!("Plugins.link(\"{name}\")"),
                        "an engine facade or explicitly configured registration-only shell; native DLLs are never loaded",
                    ));
                }
                let first = !rt.host().loaded_plugins.contains(&name);
                // The M2 Motion distributions share one global class set.
                if matches!(name.as_str(), "motionplayer.dll" | "motionplayer_nod3d.dll" | "emoteplayer.dll") {
                    crate::motion_plugin::install(rt);
                }
                if first && crate::surfaces::known(&name) {
                    crate::surfaces::install(rt, &name);
                }
                if first && let Some(install) = facade(&name).and_then(|f| f.install) {
                    install(rt, &name)?;
                }
                rt.host_mut().loaded_plugins.insert(name);
                Ok(Variant::Void)
            }),
            ("linkZ", |rt, _, args| crate::protect_plugin::link_z(rt, args)),
            ("unlink", |rt, _, args| {
                let name = canonical(&string(&args, 0, "Plugins.unlink")?)?;
                // A live engine facade owns native objects. Unloading their class
                // while those objects exist is unsupported, as opposed to a false
                // success that leaves an apparently unlinked working implementation.
                if facade(&name).is_some() && rt.host().loaded_plugins.contains(&name) {
                    return Ok(Variant::Integer(0));
                }
                Ok(Variant::Integer(
                    rt.host_mut().loaded_plugins.remove(&name) as i64
                ))
            }),
            ("getList", |rt, _, _| {
                let names = rt
                    .host()
                    .loaded_plugins
                    .iter()
                    .cloned()
                    .map(Variant::String)
                    .collect();
                Ok(Variant::Object(rt.alloc_array_object(names)))
            }),
            ("getStatus", |rt, _, args| {
                let name = canonical(&string(&args, 0, "Plugins.getStatus")?)?;
                let h = rt.alloc_dictionary_object();
                rt.set_object_member(h, "name", Variant::String(name.clone()));
                rt.set_object_member(
                    h,
                    "kind",
                    Variant::String(kind(rt, &name).unwrap_or("unsupported").into()),
                );
                rt.set_object_member(
                    h,
                    "loaded",
                    Variant::Integer(rt.host().loaded_plugins.contains(&name) as i64),
                );
                let capability = facade(&name).map_or("", |f| f.capability);
                rt.set_object_member(h, "capability", Variant::String(capability.into()));
                Ok(Variant::Object(h))
            }),
        ],
    );
    rt.register_global_native("CanLoadPlugin", |rt: &mut Rt, _, args: Vec<Variant>| {
        let name = canonical(&string(&args, 0, "CanLoadPlugin")?)?;
        // Availability means a supported registration, never the presence of
        // an arbitrary binary that this process cannot execute.
        Ok(Variant::Integer(kind(rt, &name).is_some() as i64))
    });
}

/// PluginImpl::TVPLoadPluigins: ASCII filename order, executable/system/plugin
/// directories, TPM files only. Implemented facades register through Plugins.link;
/// unknown modules fail visibly before executing startup.tjs.
pub(crate) fn autoload(rt: &mut Rt) -> anyhow::Result<()> {
    let modules = rt.host().storage()?.autoload_modules(rt.host().exe_bits == 64)?;
    let plugins = rt.global_member("Plugins").object_handle()
        .ok_or_else(|| anyhow::anyhow!("Plugins namespace absent"))?;
    for module in modules {
        rt.call_object_method(plugins, "link", vec![Variant::String(module.clone())])
            .map_err(|e| anyhow::anyhow!("autoload {module}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn offline_facades_link_in_fresh_clients() {
    use crate::host::KrkrHost;
    let assets = tempfile::tempdir().unwrap();
    let saves = tempfile::tempdir().unwrap();
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(assets.path(), saves.path()).unwrap();
    let client = crysirror_core::state::ClientId(1);
    vfs.register(client, "krkr", "links").unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut errors = Vec::new();
    for f in FACADES {
        assert!(seen.insert(f.name), "duplicate facade {}", f.name);
        if matches!(f.name, "krkrsteam.dll" | "dmmcloud.dll") {
            continue;
        }
        let mut rt = Rt::with_host(KrkrHost::new([64, 64], "default".into()));
        for codec in ["opus", "vorbis", "ms-adpcm", "tcwf"] {
            if crysirror_audio::decoder::codec_supported(codec) {
                rt.host_mut().audio_codecs.insert(codec.into());
            }
        }
        rt.host_mut().storage = Some(crate::storage::Storage::new(vfs.storage(client).unwrap(), "").unwrap());
        crate::natives::install(&mut rt);
        let plugins = rt.global_member("Plugins").object_handle().unwrap();
        // Test both the autoload and explicit spellings through the public
        // dispatcher. Each module must work without an earlier link.
        let tpm = f.name.replace(".dll", ".tpm").to_uppercase();
        for key in [tpm.as_str(), f.name] {
            if let Err(e) = rt.call_object_method(plugins, "link", vec![Variant::String(key.into())]) {
                errors.push(format!("link {key}: {e}"));
                break;
            }
            assert!(rt.host().loaded_plugins.contains(f.name), "{}", f.name);
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
