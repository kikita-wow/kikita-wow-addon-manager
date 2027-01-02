//! Все случаи из `CASES.md`: один вариант на номер (З→z, О→o, С→c, У→u, М→m, В→v, П→p, И→g).
//! Тексты — ключи `case.<номер>` в `lang/*.txt`, у показываемого случая одно действие.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaseAction {
    /// Сообщение без кнопки: программа справляется сама.
    Wait,
    Retry,
    PickFolder,
    Update,
    UpdateApp,
    Restore,
    StopVoiceAndUpdate,
    Cancel,
    Journal,
    OpenSettings,
    DownloadModel,
    StartVoice,
    Play,
}

impl CaseAction {
    pub fn label(self) -> &'static str {
        match self {
            CaseAction::Wait => "",
            CaseAction::Retry | CaseAction::Play => "act.retry",
            CaseAction::PickFolder => "act.pick-folder",
            CaseAction::Update => "act.update",
            CaseAction::UpdateApp => "act.update-app",
            CaseAction::Restore => "act.restore",
            CaseAction::StopVoiceAndUpdate => "act.stop-voice-update",
            CaseAction::Cancel => "act.cancel",
            CaseAction::Journal => "act.journal",
            CaseAction::OpenSettings => "act.open-settings",
            CaseAction::DownloadModel => "act.download-model",
            CaseAction::StartVoice => "act.start-voice",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Spec {
    /// «Игрок видит и делает: ничего».
    Silent,
    Shown(CaseAction),
}

macro_rules! cases {
    ($($variant:ident $code:literal $spec:expr;)*) => {
        // часть случаев пока только описана: настоящие сбои появятся с ядром
        #[allow(dead_code)]
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Case { $($variant),* }

        #[allow(dead_code)]
        impl Case {
            pub const ALL: &'static [Case] = &[$(Case::$variant),*];

            pub fn code(self) -> &'static str {
                match self { $(Case::$variant => $code),* }
            }
            pub fn key(self) -> &'static str {
                match self { $(Case::$variant => concat!("case.", $code)),* }
            }
            pub fn spec(self) -> Spec {
                use CaseAction::*;
                use Spec::*;
                match self { $(Case::$variant => $spec),* }
            }
        }
    };
}

cases! {
    Z1 "z1" Shown(Update); Z2 "z2" Shown(Wait); Z3 "z3" Shown(PickFolder); Z4 "z4" Shown(PickFolder);
    Z5 "z5" Shown(PickFolder); Z6 "z6" Shown(PickFolder); Z7 "z7" Shown(Retry); Z8 "z8" Silent;
    Z9 "z9" Silent; Z10 "z10" Shown(Journal); Z11 "z11" Silent; Z12 "z12" Shown(Journal);
    Z13 "z13" Silent; Z14 "z14" Shown(Wait); Z15 "z15" Shown(PickFolder);
    O1 "o1" Shown(Update); O2 "o2" Shown(Wait); O3 "o3" Shown(Retry); O4 "o4" Shown(Retry);
    O5 "o5" Shown(Retry); O6 "o6" Shown(Wait); O7 "o7" Shown(Retry); O8 "o8" Shown(Wait);
    O9 "o9" Shown(Retry); O10 "o10" Shown(Retry); O11 "o11" Silent; O12 "o12" Shown(Retry);
    O13 "o13" Shown(UpdateApp); O14 "o14" Shown(Wait);
    C1 "c1" Shown(Wait); C2 "c2" Shown(Retry); C3 "c3" Shown(Retry); C4 "c4" Shown(Cancel);
    C5 "c5" Shown(Retry); C6 "c6" Shown(Retry); C7 "c7" Shown(Retry); C8 "c8" Shown(Wait);
    C9 "c9" Silent; C10 "c10" Shown(Retry); C11 "c11" Shown(Retry); C12 "c12" Shown(Retry);
    U1 "u1" Shown(Wait); U2 "u2" Shown(Retry); U3 "u3" Shown(Cancel); U4 "u4" Shown(Cancel);
    U5 "u5" Shown(StopVoiceAndUpdate); U6 "u6" Shown(Retry); U7 "u7" Shown(Retry); U8 "u8" Shown(Retry);
    U9 "u9" Shown(Retry); U10 "u10" Shown(Restore); U11 "u11" Shown(Journal); U12 "u12" Shown(Wait);
    U13 "u13" Silent; U14 "u14" Silent; U15 "u15" Shown(Restore); U16 "u16" Silent;
    U17 "u17" Silent; U18 "u18" Silent; U19 "u19" Shown(Journal); U20 "u20" Shown(Retry);
    M1 "m1" Shown(Cancel); M2 "m2" Shown(Retry); M3 "m3" Shown(Retry); M4 "m4" Shown(Restore);
    M5 "m5" Shown(UpdateApp); M6 "m6" Shown(Cancel); M7 "m7" Shown(DownloadModel); M8 "m8" Shown(Wait);
    M9 "m9" Shown(Retry);
    V1 "v1" Shown(Wait); V2 "v2" Shown(OpenSettings); V3 "v3" Shown(Wait); V4 "v4" Shown(StartVoice);
    V5 "v5" Shown(Journal); V6 "v6" Shown(Wait); V7 "v7" Shown(Journal);
    V9 "v9" Shown(Retry); V10 "v10" Shown(Wait); V11 "v11" Shown(Retry);
    P1 "p1" Shown(UpdateApp); P2 "p2" Shown(Wait); P3 "p3" Shown(Journal); P4 "p4" Silent;
    P5 "p5" Shown(Retry);
    G1 "g1" Shown(Play);
}

#[allow(dead_code)] // разбор нужен для будущего `--scenario case:<номер>`
impl Case {
    /// `s02`, `c2`, `z15` — латиницей, ведущий ноль и `s` вместо `c` допустимы.
    pub fn parse(code: &str) -> Option<Case> {
        let code = code.to_ascii_lowercase();
        let (letter, number) = code.split_at_checked(1)?;
        let letter = if letter == "s" { "c" } else { letter };
        let number: u32 = number.parse().ok()?;
        let wanted = format!("{letter}{number}");
        Case::ALL.iter().copied().find(|c| c.code() == wanted)
    }
}

/* ---------- Ошибки ядра → случаи. Только здесь. ---------- */
use kikita_game::Error as Game;
use kikita_net::{Error as Net, Stage as NetStage};

/// `download` — сбой во время загрузки файла, а не проверки обновлений.
pub fn from_net(error: &Net, download: bool) -> Case {
    use kikita_net::BadResponse;
    match error {
        Net::Offline => Case::O3,
        Net::HostNotFound { .. } => Case::O4,
        Net::Connection { .. } if download => Case::C2,
        Net::Connection { .. } => Case::O4,
        Net::Timeout {
            stage: NetStage::Data,
            ..
        } => Case::C3,
        Net::Timeout {
            stage: NetStage::Connect | NetStage::Response,
            ..
        } => Case::O5,
        Net::Tls {
            clock_suspect: true,
            ..
        } => Case::O10,
        Net::Tls {
            clock_suspect: false,
            ..
        } => Case::O4,
        Net::RateLimited { .. } => Case::O6,
        Net::Server { .. } => Case::O7,
        Net::NotFound | Net::Http { .. } => Case::C7,
        Net::BadResponse(
            BadResponse::Portal
            | BadResponse::Malformed
            | BadResponse::MissingDigest
            | BadResponse::Redirect,
        ) => Case::O9,
        Net::ForbiddenUrl { .. } | Net::InvalidCatalog { .. } => Case::O12,
        Net::TooLarge { .. } | Net::SizeMismatch { .. } => Case::C6,
        Net::ChecksumMismatch => Case::C5,
        Net::BadArchive { .. } => Case::U8,
        Net::NeedsNewerApp => Case::O13,
        Net::Cancelled => Case::C8,
        Net::Suspended => Case::C9,
        Net::Busy { .. } | Net::FileBlocked { .. } => Case::C12,
        Net::NoSpace { .. } => Case::C11,
        Net::Disk { .. } => Case::U6,
    }
}

pub fn from_game(error: &Game) -> Case {
    match error {
        Game::NotGame { .. } => Case::Z4,
        Game::WrongVersion { .. } => Case::Z5,
        Game::GameRunning { .. } => Case::U4,
        Game::NoPermission { .. } => Case::U6,
        Game::Busy { .. } | Game::AddonModified { .. } | Game::AnotherOperation => Case::U7,
        Game::NoSpace { .. } => Case::C11,
        Game::BadArchive(_) | Game::BadSpec => Case::U8,
        Game::UnsafePath { .. } => Case::Z8,
        Game::Cancelled => Case::C8,
        Game::RollbackFailed { .. } => Case::U10,
        Game::Recovery { .. } => Case::Z12,
        Game::NewerSettings { .. } => Case::Z10,
        Game::Io { .. } => Case::U9,
    }
}
