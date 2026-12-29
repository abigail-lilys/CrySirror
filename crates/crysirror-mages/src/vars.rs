// SPDX-License-Identifier: MPL-2.0
//! The script's shared words and flags, with the numbers of those the engine uses.

use anyhow::{Context, Result};
use std::ops::{Index, IndexMut};

const WORDS: usize = 8000;
const FLAG_BYTES: usize = 1000;

#[derive(Clone)]
pub struct Vars {
    pub work: Vec<i32>,
    pub flags: Vec<u8>,
}

impl Default for Vars {
    fn default() -> Self {
        Self {
            work: vec![0; WORDS],
            flags: vec![0; FLAG_BYTES],
        }
    }
}

impl Vars {
    /// A word by a number the script worked out.
    pub fn word(&mut self, index: i32) -> Result<&mut i32> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.work.get_mut(index))
            .with_context(|| format!("word {index} is out of range"))
    }

    pub fn flag(&self, index: usize) -> bool {
        self.flags
            .get(index / 8)
            .is_some_and(|byte| byte >> (index % 8) & 1 != 0)
    }

    /// Negative numbers name no flag and are ignored, as scripts rely on it.
    pub fn script_flag(&self, index: i32) -> bool {
        usize::try_from(index).is_ok_and(|index| self.flag(index))
    }

    pub fn set_flag(&mut self, index: usize, value: bool) {
        if let Some(byte) = self.flags.get_mut(index / 8) {
            *byte = *byte & !(1 << (index % 8)) | u8::from(value) << (index % 8);
        }
    }

    pub fn set_script_flag(&mut self, index: i32, value: bool) {
        if let Ok(index) = usize::try_from(index) {
            self.set_flag(index, value);
        }
    }

    /// A color word as red, green and blue.
    pub fn color(&self, index: usize) -> [f32; 3] {
        crate::draw::rgb(self[index] as u32)
    }
}

impl Index<usize> for Vars {
    type Output = i32;
    fn index(&self, index: usize) -> &i32 {
        &self.work[index]
    }
}

impl IndexMut<usize> for Vars {
    fn index_mut(&mut self, index: usize) -> &mut i32 {
        &mut self.work[index]
    }
}

// Flags.
pub const SF_CLR_END1: usize = 801;
pub const SF_ACTORSVOICE_UNLOCK1: usize = 840;
pub const SF_MOVIE_UNLOCK1: usize = 910;
pub const SF_SAVECAPTURE: usize = 1206;
pub const SF_CHAANIME: usize = 1213;
pub const SF_SYSTEMMENUDISABLE: usize = 1221;
pub const SF_SYSTEMMENUDISABLE2: usize = 1222;
pub const SF_GAMEPAUSE: usize = 1223;
pub const SF_SAVEICON: usize = 1226;
pub const SF_MESSKIP: usize = 1233;
pub const SF_MESALLSKIP: usize = 1234;
pub const SF_MESREAD: usize = 1235;
pub const SF_MOVIE_DRAWWAIT: usize = 1236;
pub const SF_SELECTMODE: usize = 1237;
pub const SF_TITLEMODE: usize = 1240;
pub const SF_UIHIDDEN: usize = 1244;
pub const SF_SHOWWAITICON: usize = 1251;
pub const SF_LOADING: usize = 1264;
pub const SF_SAVEDISABLE: usize = 1282;
pub const SF_AUTOSAVEENABLE: usize = 1285;
pub const SF_SYSMENUDISABLE: usize = 1286;
pub const SF_MESREVDISABLE: usize = 1287;
pub const SF_MESSAVEPOINT_SSP: usize = 1288;
pub const SF_ALBUMEND: usize = 1311;
pub const SF_MANUALLOAD: usize = 1344;
pub const SF_MANUALLOAD_COMPLETE: usize = 1345;
pub const SF_MANUALLOAD_END: usize = 1347;
pub const SF_MOVIEPLAY: usize = 1823;
pub const SF_SUBMENUEXIT: usize = 1830;
pub const SF_LOADINGFROMSAVE: usize = 1835;
pub const SF_BACKLOG_NOLOG: usize = 1837;
pub const SF_MOVIECANCEL: usize = 1856;
pub const SF_MESCLEAR0: usize = 1905;
pub const SF_BG1DISP: usize = 2400;
pub const SF_CHA1DISP: usize = 2410;
pub const SF_BGEFF1DISP: usize = 2470;
pub const SF_BGEXPLOSIONVISIBLE: usize = 2480;
pub const SF_REVADDDISABLE: usize = 2483;
pub const SF_MOVIELOADPLAYFL: usize = 2486;
pub const SF_MASK_CAPTURE: usize = 2489;
pub const SF_MOVIEFL: usize = 2493;
pub const SF_MESWINDOW0OPENFL: usize = 2502;
pub const SF_DATEDISPLAY: usize = 2640;
pub const SF_SCN_CLR1: usize = 3680;

// Words.
pub const SW_TOTALPLAYTIME: usize = 990;
pub const SW_AUTOSAVERESTART: usize = 1003;
pub const SW_GAMESTATE: usize = 1012;
pub const SW_TITLEDISPCT: usize = 1014;
pub const SW_TITLECT: usize = 1016;
pub const SW_SYSSEL: usize = 1028;
pub const SW_TITLEMASKALPHA: usize = 1033;
pub const SW_TITLEMASKCOLOR: usize = 1034;
pub const SW_MOVIEMODE_ALPHA: usize = 1100;
pub const SW_MOVIEMODE_CUR: usize = 1101;
pub const SW_ACTORVOICE_ALPHA: usize = 1102;
pub const SW_ACTORVOICE_CUR: usize = 1103;
pub const SW_ALBUM_ALPHA: usize = 1105;
pub const SW_PLAYDATA_ALPHA: usize = 1131;
pub const SW_MUSICMODE_ALPHA: usize = 1132;
pub const SW_BG1POSX_OFS: usize = 1200;
pub const SW_BG1POSY_OFS: usize = 1201;
pub const SW_BG1SX_OFS: usize = 1202;
pub const SW_BG1SY_OFS: usize = 1203;
pub const SW_BG1SIZE_OFS: usize = 1204;
pub const SW_BG1LX_OFS: usize = 1205;
pub const SW_BG1LY_OFS: usize = 1206;
pub const SW_BG1ALPHA_OFS: usize = 1208;
pub const SW_CHA1POSX_OFS: usize = 1300;
pub const SW_CHA1POSY_OFS: usize = 1301;
pub const SW_CHA1ROTX_OFS: usize = 1302;
pub const SW_CHA1ROTY_OFS: usize = 1303;
pub const SW_CHA1ROTZ_OFS: usize = 1304;
pub const SW_CHA1SIZEX_OFS: usize = 1305;
pub const SW_CHA1SIZEY_OFS: usize = 1306;
pub const SW_CHA1ALPHA_OFS: usize = 1307;
pub const SW_MASK1ALPHA_OFS: usize = 1586;
pub const SW_MAINTHDP: usize = 1704;
pub const SW_SAVEERRORCODE: usize = 1733;
pub const SW_SYSMENUALPHA: usize = 1736;
pub const SW_SYSMENUCNO: usize = 1738;
pub const SW_TITLECUR1: usize = 1740;
pub const SW_TITLECUR2: usize = 1741;
pub const SW_BG1SURF: usize = 1800;
pub const SW_CHA1SURF: usize = 1850;
pub const SW_MENUCT: usize = 1903;
pub const SW_OPTIONALPHA: usize = 1904;
pub const SW_FILEALPHA: usize = 1905;
pub const SW_TIPSALPHA: usize = 1906;
pub const SW_SVSENO: usize = 2001;
pub const SW_SVBGMNO: usize = 2005;
pub const SW_SVSCRNO1: usize = 2006;
pub const SW_SVSCRNO2: usize = 2007;
pub const SW_SVSCRNO3: usize = 2008;
pub const SW_SVSCRNO4: usize = 2009;
pub const SW_SVBGNO1: usize = 2010;
pub const SW_SVCHANO1: usize = 2018;
pub const SW_CHARACTERIDMAPPING: usize = 2068;
pub const SW_ANIME0CHANO: usize = 2100;
pub const SW_MESWINDOW0ALPHA: usize = 2105;
pub const SW_SYSMESCOL1: usize = 2161;
pub const SW_TIMEYEAR: usize = 2180;
pub const SW_TIMEMONTH: usize = 2181;
pub const SW_TIMEDAY: usize = 2182;
pub const SW_TIMEHOUR: usize = 2183;
pub const SW_TIMEMINUTE: usize = 2184;
pub const SW_TIMESECOND: usize = 2185;
pub const SW_TIMEWEEK: usize = 2186;
pub const SW_SAVEFILESTATUS: usize = 2192;
pub const SW_SAVEFILENO: usize = 2193;
pub const SW_TITLE: usize = 2300;
pub const SW_PLAYTIME: usize = 2304;
pub const SW_MESWINDOW_COLOR: usize = 2308;
pub const SW_BGMREQNO: usize = 2310;
pub const SW_SEREQNO: usize = 2311;
pub const SW_BGMVOL: usize = 2314;
pub const SW_SEVOL: usize = 2315;
pub const SW_SCRIPTNO0: usize = 2320;
pub const SW_SCRIPTNO2: usize = 2322;
pub const SW_SCRIPTNO3: usize = 2323;
pub const SW_SCRIPTNO4: usize = 2324;
pub const SW_SCRIPTNO5: usize = 2325;
pub const SW_MASK1COLOR: usize = 2329;
pub const SW_MASK1ALPHA: usize = 2330;
pub const SW_MASK1PRI: usize = 2331;
pub const SW_MASK1POSX: usize = 2332;
pub const SW_MASK1POSY: usize = 2333;
pub const SW_MASK1SIZEX: usize = 2334;
pub const SW_MASK1SIZEY: usize = 2335;
pub const SW_LINEID: usize = 2345;
pub const SW_SCRIPTID: usize = 2346;
pub const SW_MOSAIC_PRI: usize = 2350;
pub const SW_FEATHERING_PRI: usize = 2351;
pub const SW_FEATHERING2_PRI: usize = 2352;
pub const SW_MOSAIC: usize = 2353;
pub const SW_FEATHERING: usize = 2354;
pub const SW_FEATHERING2: usize = 2355;
pub const SW_BG1POSX: usize = 2400;
pub const SW_BG1POSY: usize = 2401;
pub const SW_BG1SX: usize = 2402;
pub const SW_BG1SY: usize = 2403;
pub const SW_BG1SIZE: usize = 2404;
pub const SW_BG1LX: usize = 2405;
pub const SW_BG1LY: usize = 2406;
pub const SW_BG1NO: usize = 2407;
pub const SW_BG1PRI: usize = 2408;
pub const SW_BG1DISPMODE: usize = 2409;
pub const SW_BG1FADECT: usize = 2410;
pub const SW_BG1FADETYPE: usize = 2411;
pub const SW_BG1ROTZ: usize = 2412;
pub const SW_BG1ALPHA: usize = 2413;
pub const SW_BG1MASKNO: usize = 2414;
pub const SW_BG1MASKFADERANGE: usize = 2415;
pub const SW_BGLINK: usize = 2580;
pub const SW_BGLINK2: usize = 2581;
pub const SW_CHA1POSX: usize = 2600;
pub const SW_CHA1POSY: usize = 2601;
pub const SW_CHA1ROTX: usize = 2602;
pub const SW_CHA1ROTY: usize = 2603;
pub const SW_CHA1ROTZ: usize = 2604;
pub const SW_CHA1SIZEX: usize = 2605;
pub const SW_CHA1SIZEY: usize = 2606;
pub const SW_CHA1ALPHA: usize = 2607;
pub const SW_CHA1FILTER: usize = 2608;
pub const SW_CHA1NO: usize = 2609;
pub const SW_CHA1PRI: usize = 2610;
pub const SW_CHA1FACE: usize = 2612;
pub const SW_CHA1FADECT: usize = 2614;
pub const SW_CHA1FADETYPE: usize = 2615;
pub const SW_CHA1ANIME_EYE: usize = 2618;
pub const SW_CHA1ANIME_MOUTH: usize = 2619;
pub const SW_MESWIN0POSX_OFS: usize = 2780;
pub const SW_MESWIN0POSY_OFS: usize = 2781;
pub const SW_MASK_CAPTURE_PRI: usize = 3267;
pub const SW_EFF_CAP_PRI: usize = 3268;
pub const SW_EFF_CAP_BUF: usize = 3269;
pub const SW_RESTARTMASK: usize = 3318;
pub const SW_SYSMESALPHA: usize = 3370;
pub const SW_SYSMESANIMCTCUR: usize = 3371;
pub const SW_SYSMESANIMCTF: usize = 3372;
pub const SW_SINSTALL_ALL: usize = 3373;
pub const SW_EFF_WAVE_PRI: usize = 3400;
pub const SW_MESWIN0POSX: usize = 4360;
pub const SW_MESWIN0POSY: usize = 4361;
pub const SW_MESWIN0TYPE: usize = 4422;
pub const SW_MESMODE0: usize = 4423;
pub const SW_CHA1PRI2: usize = 5120;
pub const SW_MOVIE_PLAYNO: usize = 6333;
pub const SW_MOVIE_PLAYMODE: usize = 6334;
pub const SW_MOVIE_PLAYVIEW: usize = 6335;
pub const SW_MOVIE_LOADNO: usize = 6336;
pub const SW_MOVIEALPHA: usize = 6338;
pub const LR_DATE: usize = 1029;
