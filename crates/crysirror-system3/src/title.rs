//! The titles of System 1 to 3.0 and what is particular to each.
//!
//! These engines were built anew for each game, so a script alone does not
//! tell how it wants to be run. A game is known by the checksum of the first
//! 256 bytes of its scenario volumes A and B.

use Game::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Game {
    System1Generic,
    Bunkasai,
    Crescent,
    Dps,
    DpsSgFahren,
    DpsSgKatei,
    DpsSgNobunaga,
    DpsSg2Antique,
    DpsSg2Ikenai,
    DpsSg2Akai,
    DpsSg3Rabbit,
    DpsSg3Shinkon,
    DpsSg3Sotsugyou,
    Fukei,
    Intruder,
    Rance,
    Rance2,
    Rance2Hint,
    Tengu,
    Toushin,
    ToushinHint,
    LittleVampire,
    Yakata,
    GakuenSenki,
    System2Generic,
    AyumiFd,
    AyumiHint,
    AyumiProto,
    Dalk,
    DalkHint,
    Drstop,
    ProgFd,
    Rance3,
    Rance3Hint,
    Rance4,
    Rance4Opt,
    SdpsMaria,
    SdpsTono,
    SdpsKaizoku,
    Yakata2,
    System3Generic,
    AmbivalenzFd,
    AmbivalenzCd,
    DpsAll,
    FunnybeeCd,
    FunnybeeFd,
    Onlyyou,
    OnlyyouDemo,
    ProgCd,
    ProgOmake,
    Rance41,
    Rance42,
    AyumiCd,
    AyumiLive256,
    AyumiLiveFull,
    Yakata3Cd,
    Yakata3Fd,
    Hashirionna2,
    Toushin2,
    Toushin2Gd,
    Toushin2Sp,
    Otome,
    Ningyo,
    Mugen,
    NiseNaguri,
    GakuenKing,
}

#[derive(Clone, Copy, Debug)]
pub struct Title {
    pub game: Game,
    /// Name for settings and reports.
    pub id: &'static str,
    /// Major version of the engine: 1, 2 or 3.
    pub version: u8,
    pub name: &'static str,
    pub english: bool,
    crc: [u32; 2],
}

const fn row(
    game: Game,
    id: &'static str,
    version: u8,
    name: &'static str,
    english: bool,
    a: u32,
    b: u32,
) -> Title {
    Title {
        game,
        id,
        version,
        name,
        english,
        crc: [a, b],
    }
}

#[rustfmt::skip]
pub const TITLES: &[Title] = &[
    row(System1Generic, "system1_generic", 1, "System 1", false, 0, 0),
    row(Bunkasai, "bunkasai", 1, "あぶない文化祭前夜", false, 0xc80f_99b8, 0),
    row(Crescent, "crescent", 1, "クレセントムーンがぁる", false, 0x4235_1f2c, 0),
    row(Dps, "dps", 1, "D.P.S - Dream Program System", false, 0x69ea_4865, 0),
    row(DpsSgFahren, "dps_sg_fahren", 1, "D.P.S SG - Fahren Fliegen", false, 0xab4c_da48, 0xe405_d57c),
    row(DpsSgKatei, "dps_sg_katei", 1, "D.P.S SG - 家庭教師はステキなお仕事", false, 0xab4c_da48, 0x23e6_7d18),
    row(DpsSgNobunaga, "dps_sg_nobunaga", 1, "D.P.S SG - 信長の淫謀", false, 0xab4c_da48, 0x2ec1_16f2),
    row(DpsSg2Antique, "dps_sg2_antique", 1, "D.P.S SG set2 - ANTIQUE HOUSE", false, 0xab4c_da48, 0x41fe_8b3d),
    row(DpsSg2Ikenai, "dps_sg2_ikenai", 1, "D.P.S SG set2 - いけない内科検診再び", false, 0xab4c_da48, 0x6b56_2c09),
    row(DpsSg2Akai, "dps_sg2_akai", 1, "D.P.S SG set2 - 朱い夜", false, 0xab4c_da48, 0x1098_e78c),
    row(DpsSg3Rabbit, "dps_sg3_rabbit", 1, "D.P.S SG set3 - Rabbit P4P", false, 0xb77a_e133, 0xa322_8b6c),
    row(DpsSg3Shinkon, "dps_sg3_shinkon", 1, "D.P.S SG set3 - しんこんさんものがたり", false, 0xb77a_e133, 0x09b4_448a),
    row(DpsSg3Sotsugyou, "dps_sg3_sotsugyou", 1, "D.P.S SG set3 - 卒業", false, 0xb77a_e133, 0xbc45_25d8),
    row(Fukei, "fukei", 1, "婦警さんＶＸ", false, 0x026d_e326, 0),
    row(Intruder, "intruder", 1, "Intruder -桜屋敷の探索-", false, 0xa752_0fb2, 0),
    row(Rance, "rance", 1, "Rance -光をもとめて-", false, 0x2fff_bd60, 0),
    row(Rance2, "rance2", 1, "Rance 2 -反逆の少女たち-", false, 0x28f8_298f, 0),
    row(Rance2Hint, "rance2_hint", 1, "Rance 2 ヒントディスク", false, 0x2a85_e5fa, 0),
    row(Tengu, "tengu", 1, "あぶないてんぐ伝説", false, 0xc942_ff58, 0),
    row(Toushin, "toushin", 1, "闘神都市", false, 0x6232_7908, 0),
    row(ToushinHint, "toushin_hint", 1, "闘神都市 ヒントディスク", false, 0xac33_7537, 0),
    row(LittleVampire, "little_vampire", 1, "Little Vampire", false, 0x957b_cfbf, 0),
    row(LittleVampire, "little_vampire_eng", 1, "Little Vampire", true, 0x6198_5a7f, 0),
    row(Yakata, "yakata", 1, "ALICEの館", false, 0x8cef_6fa6, 0),
    row(GakuenSenki, "gakuen", 1, "学園戦記", false, 0xe4d6_ec66, 0),
    row(GakuenSenki, "gakuen_eng", 1, "Gakuen Senki", true, 0x6ba8_c102, 0),
    row(System2Generic, "system2_generic", 2, "System 2", false, 0, 0),
    row(AyumiFd, "ayumi_fd", 2, "あゆみちゃん物語", false, 0x4e2f_ed2a, 0),
    row(AyumiHint, "ayumi_hint", 2, "あゆみちゃん物語 ヒントディスク", false, 0xf6bd_963a, 0),
    row(AyumiProto, "ayumi_proto", 2, "あゆみちゃん物語 PROTO", false, 0x4e2f_5678, 0),
    row(Dalk, "dalk", 2, "DALK", false, 0x7722_7088, 0),
    row(DalkHint, "dalk_hint", 2, "DALK ヒントディスク", false, 0x4793_b843, 0),
    row(Drstop, "drstop", 2, "Dr. STOP!", false, 0x73fa_86c4, 0),
    row(ProgFd, "prog_fd", 2, "Prostudent G", false, 0x5ffb_fee7, 0),
    row(Rance3, "rance3", 2, "Rance 3 -リーザス陥落-", false, 0x47a3_99a1, 0),
    row(Rance3Hint, "rance3_hint", 2, "Rance3 ヒントディスク", false, 0x8d5e_c610, 0),
    row(Rance4, "rance4", 2, "Rance 4 教団の遺産", false, 0xebcf_aff1, 0),
    row(Rance4Opt, "rance4_opt", 2, "Rance 4 オプションディスク", false, 0xbe91_c161, 0),
    row(SdpsMaria, "sdps_maria", 2, "Super D.P.S - マリアとカンパン", false, 0xc7a2_0cdf, 0x80d4_eaca),
    row(SdpsTono, "sdps_tono", 2, "Super D.P.S - 遠野の森", false, 0xc7a2_0cdf, 0xbb1e_dff1),
    row(SdpsKaizoku, "sdps_kaizoku", 2, "Super D.P.S - うれしたのし海賊稼業", false, 0xc7a2_0cdf, 0xf818_29e3),
    row(Yakata2, "yakata2", 2, "ALICEの館II", false, 0x2df5_91ff, 0),
    row(System3Generic, "system3_generic", 3, "System 3", false, 0, 0),
    row(AmbivalenzFd, "ambivalenz_fd", 3, "AmbivalenZ −二律背反−", false, 0xa6b4_8dfe, 0),
    row(AmbivalenzCd, "ambivalenz_cd", 3, "AmbivalenZ −二律背反−", false, 0x4b10_db69, 0),
    row(DpsAll, "dps_all", 3, "D.P.S. 全部", false, 0xd48b_4ec6, 0),
    row(FunnybeeCd, "funnybee_cd", 3, "宇宙快盗ファニーBee", false, 0xe14e_3971, 0),
    row(FunnybeeFd, "funnybee_fd", 3, "宇宙快盗ファニーBee", false, 0x7312_67fa, 0),
    row(Onlyyou, "onlyyou", 3, "Only You −世紀末のジュリエット達−", false, 0x832a_eb97, 0),
    row(OnlyyouDemo, "onlyyou_demo", 3, "Only You −世紀末のジュリエット達− デモ版", false, 0xc1d1_3e44, 0),
    row(ProgCd, "prog_cd", 3, "Prostudent G", false, 0xfb0e_4a63, 0),
    row(ProgOmake, "prog_omake", 3, "Prostudent G おまけ", false, 0x8ba1_8bff, 0),
    row(Rance41, "rance41", 3, "ランス 4.1 〜お薬工場を救え！〜", false, 0xa43f_b4b6, 0),
    row(Rance41, "rance41_eng", 3, "Rance 4.1 ~Save the Medicine Plant!~", true, 0xc39c_a9e6, 0),
    row(Rance42, "rance42", 3, "ランス 4.2 〜エンジェル組〜", false, 0x04d2_4d1e, 0),
    row(Rance42, "rance42_eng", 3, "Rance 4.2 ~Angel Army~", true, 0x07e4_6c85, 0),
    row(AyumiCd, "ayumi_cd", 3, "あゆみちゃん物語", false, 0xd2be_d9ee, 0),
    row(AyumiLive256, "ayumi_live_256", 3, "あゆみちゃん物語 実写版", false, 0x00d1_5a2b, 0),
    row(AyumiLiveFull, "ayumi_live_full", 3, "あゆみちゃん物語 フルカラー実写版", false, 0x5f66_ff1d, 0),
    row(Yakata3Cd, "yakata3_cd", 3, "アリスの館3", false, 0x7f8f_5e2a, 0),
    row(Yakata3Fd, "yakata3_fd", 3, "アリスの館3", false, 0x58eb_cc99, 0),
    row(Hashirionna2, "hashirionna2", 3, "走り女2", false, 0x09f4_7cbd, 0),
    row(Toushin2, "toushin2", 3, "闘神都市II", false, 0xe27d_d441, 0),
    row(Toushin2Gd, "toushin2_gd", 3, "闘神都市2 グラフィックディスク", false, 0xb5eb_a798, 0),
    row(Toushin2Sp, "toushin2_sp", 3, "闘神都市2 そして、それから…", false, 0x2172_c7b2, 0),
    row(Otome, "otome", 3, "乙女戦記", false, 0x49a4_db15, 0),
    row(Ningyo, "ningyo", 3, "人魚 -蘿子-", false, 0xd491_e7ab, 0),
    row(Mugen, "mugen", 3, "夢幻泡影", false, 0xbb27_d1ba, 0),
    row(NiseNaguri, "nise_naguri", 3, "にせなぐりまくりたわあ", false, 0xfabe_6302, 0),
    row(GakuenKing, "gakuen_king", 3, "学園KING -日出彦 学校をつくる-", false, 0xd1bf_243b, 0),
];

/// Bytes of a volume that the checksum covers.
pub const CHECKED: usize = 256;

/// The checksum of ZIP, PNG and the rest.
pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |c, &d| {
        (0..8).fold(c ^ u32::from(d), |c, _| {
            c >> 1 ^ if c & 1 != 0 { 0xedb8_8320 } else { 0 }
        })
    })
}

impl Title {
    pub fn by_id(id: &str) -> Option<&'static Self> {
        TITLES.iter().find(|t| t.id == id)
    }
    /// The title for the checksums of volumes A and B.
    pub fn by_checksum(a: u32, b: u32) -> Option<&'static Self> {
        TITLES
            .iter()
            .find(|t| t.crc[0] != 0 && t.crc[0] == a && (t.crc[1] == 0 || t.crc[1] == b))
    }
    /// A game that is not listed, of a known version.
    pub fn unknown(version: u8) -> &'static Self {
        let game =
            [System1Generic, System2Generic, System3Generic][usize::from(version.clamp(1, 3)) - 1];
        TITLES.iter().find(|t| t.game == game).unwrap_or(&TITLES[0])
    }
    /// File with volume A of the scenario.
    pub fn scenario(&self) -> &'static str {
        match self.game {
            Rance2Hint => "GDISK.DAT",
            ProgOmake => "AGAME.DAT",
            NiseNaguri => "ADISK.PAT",
            _ => "ADISK.DAT",
        }
    }
    /// List of the verbs and objects.
    pub fn words(&self) -> &'static str {
        match self.game {
            Rance2Hint => "GG00.DAT",
            _ => "AG00.DAT",
        }
    }
}

/// Every name a scenario volume A can have.
pub const SCENARIOS: [&str; 4] = ["ADISK.DAT", "AGAME.DAT", "GDISK.DAT", "ADISK.PAT"];

impl Game {
    pub fn is_dps(self) -> bool {
        matches!(
            self,
            Dps | DpsSgFahren
                | DpsSgKatei
                | DpsSgNobunaga
                | DpsSg2Antique
                | DpsSg2Ikenai
                | DpsSg2Akai
                | DpsSg3Rabbit
                | DpsSg3Shinkon
                | DpsSg3Sotsugyou
        )
    }
    pub fn is_sdps(self) -> bool {
        matches!(self, SdpsMaria | SdpsTono | SdpsKaizoku)
    }
    pub fn is_rance4x(self) -> bool {
        matches!(self, Rance41 | Rance42)
    }
    pub fn is_ayumi_fd(self) -> bool {
        matches!(self, AyumiFd | AyumiHint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_name_titles() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let t = |a, b| Title::by_checksum(a, b).map(|t| t.id);
        assert_eq!(t(0xa43f_b4b6, 5), Some("rance41"));
        // Volumes A of one set are alike, and volume B tells its games.
        assert_eq!(t(0xc7a2_0cdf, 0xbb1e_dff1), Some("sdps_tono"));
        assert_eq!(t(0xc7a2_0cdf, 0), None);
        assert_eq!(t(0, 0), None);
        for (i, a) in TITLES.iter().enumerate() {
            assert!(TITLES[i + 1..].iter().all(|b| a.id != b.id));
        }
        assert_eq!(Title::unknown(2).version, 2);
    }
}
