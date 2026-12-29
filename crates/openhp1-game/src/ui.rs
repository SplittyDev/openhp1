use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use egui::{Align2, Color32, FontId, Id, LayerId, Order, Pos2, Rect, Sense, TextureHandle, Vec2};
use openhp1_audio::AudioClip;
use openhp1_package::{ConfigEntry, GameSettings, ObjectReference, PackageStore, ResolvedObject};
use openhp1_render::{AmbientOcclusion, Antialiasing, DisplaySettings, RendererMode, ToneMapper};
use openhp1_runtime::{
    ActorAction, BossHealthUiState, HudGameKind, PlayerUiState, ScriptRuntime, Value,
};
use openhp1_shell::{
    ActorActionOutcome, ColorDepth, Frontend, FrontendAction, FrontendLoad, GameplaySettings,
    GraphicsSettings, OptionsState, RESOLUTION_PRESETS,
};
use openhp1_texture::{Palette, Texture};

const REFERENCE_SIZE: Vec2 = Vec2::new(640.0, 480.0);
const STORY_MIN_TIME_ON_PAGE: Duration = Duration::from_secs(2);
const STORY_SOUND_ADVANCE: Duration = Duration::from_millis(100);
const STORY_TRAILING_TIME: Duration = Duration::from_secs(1);
const QUIDDITCH_FIXTURES: [QuidditchFixture; 6] = [
    QuidditchFixture::new(0, 3, 1, 2, "Quid_SlythA.unr"),
    QuidditchFixture::new(0, 1, 2, 3, "Quid_RavenA.unr"),
    QuidditchFixture::new(0, 2, 1, 3, "Quid_HuffleA.unr"),
    QuidditchFixture::new(3, 0, 2, 1, "Quid_SlythB.unr"),
    QuidditchFixture::new(1, 0, 3, 2, "Quid_RavenB.unr"),
    QuidditchFixture::new(2, 0, 3, 1, "Quid_HuffleB.unr"),
];
const QUIDDITCH_FINAL_LEVELS: [&str; 4] =
    ["", "Quid_RavenC.unr", "Quid_HuffleC.unr", "Quid_SlythC.unr"];
const STORY_BOOKS: [&[(&str, &str)]; 17] = [
    &[
        ("CommonRoom", "storybook_new_7"),
        ("CommonRoom", "storybook_new_8"),
    ],
    &[("HarryGetsBroom", "storybook_new_4")],
    &[("HarryStudy", "storybook_new_3")],
    &[
        ("3_1_", "StoryBook1"),
        ("3_2_", "StoryBook2"),
        ("3_3_", "StoryBook3"),
        ("3_3_", "StoryBook52"),
        ("3_4_", "StoryBook4"),
        ("3_5_", "StoryBook5"),
        ("3_5_", "storybook_new_20"),
        ("3_6_", "storybook50"),
        ("6_6_", "storybook_new_21"),
        ("3_7_", "StoryBook7"),
        ("3_7_", "StoryBook53"),
        ("3_7_", "StoryBook54"),
        ("3_7_", "StoryBook55"),
        ("3_7_", "StoryBook49"),
    ],
    &[
        ("4_1_", "StoryBook9"),
        ("4_1_", "StoryBook10"),
        ("4_2_", "StoryBook11"),
        ("4_2_", "StoryBook12"),
        ("4_1_", "StoryBook13"),
        ("4_1_", "StoryBook14"),
        ("4_2_", "StoryBook15"),
        ("4_2_", "StoryBook16"),
    ],
    &[
        ("QuidditchVictory", "storybook_new_6"),
        ("HermioneLibrary", "storybook_new_9"),
        ("HarryGetsCloak", "storybook_new_4"),
        ("5_1_", "StoryBook17"),
        ("5_1_", "StoryBook18"),
        ("HarryStudy", "storybook_new_1"),
    ],
    &[
        ("6_1_", "StoryBook29"),
        ("6_1_", "StoryBook30"),
        ("6_1_", "StoryBook31"),
        ("6_2_", "StoryBook44"),
        ("6_3_", "StoryBook45"),
        ("6_4_", "StoryBook46"),
        ("6_5_", "StoryBook34"),
        ("6_5_", "StoryBook35"),
        ("6_6_", "StoryBook37"),
        ("8_0_", "StoryBook38"),
        ("6_6_", "StoryBook39"),
        ("6_7_", "StoryBook40"),
        ("6_8_", "StoryBook41"),
    ],
    &[],
    &[],
    &[("QuidditchVictory", "storybook_new_5")],
    &[],
    &[],
    &[],
    &[
        ("5_3_", "StoryBook21"),
        ("5_4_", "StoryBook23"),
        ("5_5_", "storybook_new_10"),
        ("5_5_", "storybook_new_11"),
        ("5_6_", "StoryBook24"),
        ("5_6_", "StoryBook25"),
        ("5_6_", "StoryBook26"),
        ("5_6_", "StoryBook28"),
    ],
    &[("CommonRoom", "storybook_new_2")],
    &[("5_2_", "StoryBook20")],
    &[("TempCredits0_", "")],
];
const CREDITS_LINES: &[&str] = &[
    "Executive Producers",
    "Dan Elenbaas",
    "David Mann",
    "",
    "Producer",
    "Elizabeth Smith",
    "",
    "Creative Director",
    "Phil Trumbo",
    "",
    "Director of Design",
    "Kris Summers",
    "",
    "Director of QA",
    "Jack Brummet",
    "",
    "Lead Programmer",
    "Glen Kirk",
    "",
    "Lead Artist",
    "Christopher Vuchetich",
    "",
    "Composer",
    "Jeremy Soule",
    "",
    "Programming",
    "Chris Phillips",
    "David Lawson",
    "Fraser Thompson",
    "Paul Furio",
    "Peter Kolarov",
    "",
    "Art",
    "Sharon Plotkin",
    "Kerwin Burton",
    "Tiffany Vongerichten",
    "Bill Sears",
    "Eric Gingrich",
    "Lorian Kiesel",
    "",
    "Animation",
    "Nathan Hocken",
    "Laura Smith",
    "",
    "Design and Level Design",
    "Benjamin Golus",
    "Chad Verrall",
    "Jordan Thomas",
    "",
    "Sound Design",
    "Mark Yeend",
    "",
    "Production Manager",
    "Frank Peterson",
    "",
    "Art Coordinator",
    "Aspen Price",
    "",
    "Additional Art",
    "David Stevenson",
    "Forrest Keyes",
    "Jason Zayas",
    "Jeff Willis",
    "Bill Meyer",
    "Keith Himebaugh",
    "Les Betterley",
    "Lynne Startup",
    "Mike Ingrassia",
    "Mike Prittie",
    "Todd Lovering",
    "Tony Ravo",
    "",
    "QA Test Lead",
    "Cheryl Penick",
    "",
    "Testing",
    "Jason Bay",
    "",
    "Special Thanks",
    "Steve Ettinger",
    "Daryle Conners",
    "JC Connors",
    "Laurie Bauman",
    "Mike Dean",
    "Stephanie Hertager",
    "Susan DeMerit",
    "Aaron Rice",
    "Kevin Burdick",
    "Curtis Asplund",
];
const WIZARD_CARDS: [(i32, &str, &str); 25] = [
    (101, "Dumbledore", "wizard_card_new_04b"),
    (2, "Cornelius", "wizard_card_new_10"),
    (69, "Bertie", "wizard_card_new_23"),
    (17, "Morgan", "wizard_card_new_07"),
    (41, "Godric", "wizard_card_new_17"),
    (72, "Helga", "wizard_card_new_24"),
    (49, "Elladora", "wizard_card_new_20"),
    (1, "Merlin", "wizard_card_new_01"),
    (10, "Burdock", "wizard_card_new_02"),
    (18, "Uric", "wizard_card_new_08"),
    (57, "Gifford", "wizard_card_new_21"),
    (83, "Roderic", "wizard_card_new_27"),
    (100, "Harry", "wizard_card_new_03"),
    (82, "Rowena", "wizard_card_new_26"),
    (19, "Newt", "wizard_card_new_09"),
    (8, "Derwent", "wizard_card_new_25"),
    (48, "Salizar", "wizard_card_new_19"),
    (47, "Edgar", "wizard_card_new_18"),
    (28, "Tilly", "wizard_card_new_12"),
    (37, "Cassandra", "wizard_card_new_15"),
    (24, "Adalbert", "wizard_card_new_11"),
    (62, "Ignatia", "wizard_card_new_22"),
    (96, "Hengist", "wizard_card_new_28"),
    (35, "Bowman", "wizard_card_new_14"),
    (11, "Herpo", "wizard_card_new_05"),
];

pub(crate) enum Action {
    Exit,
    LoadSave(u32),
    LoadLevel(String),
    NewGame(u32),
    PlayUiSound(AudioClip),
    AddCard(i32),
    DispatchStoryEvent(String),
    Resume,
    ApplyGraphics(GraphicsSettings),
    SaveGraphics(GraphicsSettings),
    SaveGameplay(GameplaySettings),
    SetMouseSensitivity(f32),
    SetMusicVolume(u8),
    SetSoundVolume(u8),
    SetAutoJump(bool),
    SetInvertBroom(bool),
}

impl Action {
    /// Translates an HP1 menu request into the shell's vocabulary, naming the
    /// HP1 player-script functions that implement it.
    fn into_frontend(self) -> FrontendAction {
        let call = |name, arguments, capture_input| FrontendAction::CallPlayerFunction {
            name,
            arguments,
            capture_input,
        };
        match self {
            Self::Exit => FrontendAction::Exit,
            Self::LoadSave(slot) => FrontendAction::LoadSave(slot),
            Self::LoadLevel(level) => FrontendAction::LoadLevel(level),
            Self::NewGame(slot) => FrontendAction::NewGame {
                slot,
                map: <GameUi as Frontend>::NEW_GAME_MAP.to_owned(),
            },
            Self::PlayUiSound(clip) => FrontendAction::PlayUiSound(clip),
            Self::AddCard(id) => call("addcard", vec![Value::Int(id)], false),
            Self::DispatchStoryEvent(event) => call(
                "TriggerEvent",
                vec![Value::NameText(event), Value::Object(0), Value::Object(0)],
                true,
            ),
            Self::Resume => FrontendAction::Resume,
            Self::ApplyGraphics(settings) => FrontendAction::ApplyGraphics(settings),
            Self::SaveGraphics(settings) => FrontendAction::SaveGraphics(settings),
            Self::SaveGameplay(settings) => FrontendAction::SaveGameplay(settings),
            Self::SetMouseSensitivity(sensitivity) => {
                call("SetSensitivity", vec![Value::Float(sensitivity)], false)
            }
            Self::SetMusicVolume(volume) => FrontendAction::SetMusicVolume(volume),
            Self::SetSoundVolume(volume) => FrontendAction::SetSoundVolume(volume),
            Self::SetAutoJump(enabled) => call("AutoJump", vec![Value::Bool(enabled)], false),
            Self::SetInvertBroom(enabled) => {
                call("InvertBroomPitch", vec![Value::Bool(enabled)], false)
            }
        }
    }
}

impl Frontend for GameUi {
    const NEW_GAME_MAP: &'static str = "Lev_Tut1.unr";

    type Session = QuidditchLeague;

    fn load(context: &egui::Context, load: FrontendLoad<'_>) -> Result<Self> {
        GameUi::load(
            context,
            load.game_root,
            load.map,
            load.settings,
            load.save_dir,
            load.options,
        )
    }

    fn is_open(&self) -> bool {
        GameUi::is_open(self)
    }

    fn pauses_game(&self) -> bool {
        GameUi::pauses_game(self)
    }

    fn escape(&mut self) -> bool {
        GameUi::escape(self)
    }

    fn open_pause(&mut self) {
        GameUi::open_pause(self);
    }

    fn ui(&mut self, context: &egui::Context) {
        GameUi::ui(self, context);
    }

    fn take_action(&mut self) -> Option<FrontendAction> {
        GameUi::take_action(self).map(Action::into_frontend)
    }

    fn set_player_state(&mut self, player: PlayerUiState) {
        GameUi::set_player_state(self, player);
    }

    fn set_graphics_settings(&mut self, settings: GraphicsSettings) {
        GameUi::set_graphics_settings(self, settings);
    }

    fn session(&self) -> QuidditchLeague {
        GameUi::session(self)
    }

    fn restore_session(&mut self, session: QuidditchLeague) {
        GameUi::restore_session(self, session);
    }

    fn handle_actor_action(&mut self, action: ActorAction) -> Result<ActorActionOutcome> {
        match action {
            ActorAction::StoryBookInterlude {
                story,
                event_when_done,
                ..
            } => {
                self.start_storybook_interlude(story, event_when_done)?;
                Ok(ActorActionOutcome::Handled { opened_ui: true })
            }
            ActorAction::UnlockQuidditch { level, .. } => {
                self.unlock_quidditch(level)?;
                Ok(ActorActionOutcome::Handled { opened_ui: false })
            }
            ActorAction::FinishQuidditchMatch {
                team0_score,
                opponent_score,
                ..
            } => {
                self.finish_quidditch_match(team0_score, opponent_score);
                Ok(ActorActionOutcome::Handled { opened_ui: true })
            }
            action => Ok(ActorActionOutcome::NotHandled(action)),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Page {
    Main,
    Slots,
    Options,
    Graphics,
    Gameplay,
    Quidditch,
    Report,
    Folio,
    StoryBook,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum QuidditchScreen {
    Start,
    Instructions,
    Matchup,
    Results,
    FinalResults,
}

#[derive(Clone, Copy)]
struct QuidditchFixture {
    home: usize,
    visitor: usize,
    other_home: usize,
    other_visitor: usize,
    level: &'static str,
}

impl QuidditchFixture {
    const fn new(
        home: usize,
        visitor: usize,
        other_home: usize,
        other_visitor: usize,
        level: &'static str,
    ) -> Self {
        Self {
            home,
            visitor,
            other_home,
            other_visitor,
            level,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct QuidditchScore {
    home: i32,
    visitor: i32,
    other_home: i32,
    other_visitor: i32,
}

#[derive(Clone, Copy, Default)]
struct QuidditchTeam {
    wins: i32,
    losses: i32,
    points: i32,
}

#[derive(Clone)]
pub(crate) struct QuidditchLeague {
    screen: QuidditchScreen,
    current_game: usize,
    finals: bool,
    final_teams: [usize; 2],
    scores: [QuidditchScore; 7],
    teams: [QuidditchTeam; 4],
    random: u64,
}

impl Default for QuidditchLeague {
    fn default() -> Self {
        Self {
            screen: QuidditchScreen::Start,
            current_game: 0,
            finals: false,
            final_teams: [0, 1],
            scores: [QuidditchScore::default(); 7],
            teams: [QuidditchTeam::default(); 4],
            random: 1,
        }
    }
}

impl QuidditchLeague {
    fn restart(&mut self) {
        *self = Self {
            screen: QuidditchScreen::Instructions,
            random: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(1, |duration| duration.as_nanos() as u64)
                .max(1),
            ..Self::default()
        };
    }

    fn fixture(&self) -> QuidditchFixture {
        if !self.finals {
            return QUIDDITCH_FIXTURES[self.current_game];
        }
        let [home, visitor] = self.final_teams;
        let opponent = if home == 0 { visitor } else { home };
        QuidditchFixture::new(
            home,
            visitor,
            home,
            visitor,
            if home == 0 || visitor == 0 {
                QUIDDITCH_FINAL_LEVELS[opponent]
            } else {
                ""
            },
        )
    }

    fn finish(&mut self, team0_score: i32, opponent_score: i32) {
        let fixture = self.fixture();
        let score_index = self.current_game;
        let team0_played = fixture.home == 0 || fixture.visitor == 0;
        if team0_played {
            let (home, visitor) = if fixture.home == 0 {
                (team0_score, opponent_score)
            } else {
                (opponent_score, team0_score)
            };
            self.scores[score_index].home = home;
            self.scores[score_index].visitor = visitor;
            self.record_result(fixture.home, fixture.visitor, home, visitor);
        }
        if !self.finals || !team0_played {
            let mut home = (6 + self.rand8()) * 10;
            let mut visitor = (6 + self.rand8()) * 10;
            if home == visitor {
                home += 10;
            }
            if home > visitor {
                home += 150;
            } else {
                visitor += 150;
            }
            self.scores[score_index].other_home = home;
            self.scores[score_index].other_visitor = visitor;
            self.record_result(fixture.other_home, fixture.other_visitor, home, visitor);
        }
        if self.finals {
            self.screen = QuidditchScreen::FinalResults;
        } else {
            self.current_game += 1;
            if self.current_game == QUIDDITCH_FIXTURES.len() {
                self.finals = true;
                let standings = self.sort_teams();
                self.final_teams = [standings[0], standings[1]];
            }
            self.screen = QuidditchScreen::Results;
        }
    }

    fn record_result(&mut self, home: usize, visitor: usize, home_score: i32, visitor_score: i32) {
        if home_score > visitor_score {
            self.teams[home].wins += 1;
            self.teams[visitor].losses += 1;
        } else {
            self.teams[visitor].wins += 1;
            self.teams[home].losses += 1;
        }
        self.teams[home].points += home_score;
        self.teams[visitor].points += visitor_score;
    }

    fn sort_teams(&mut self) -> [usize; 4] {
        let mut standings = [usize::MAX; 4];
        for team in 0..self.teams.len() {
            let mut position = 0;
            for other in 0..self.teams.len() {
                if team == other {
                    continue;
                }
                if self.teams[team].wins < self.teams[other].wins
                    || (self.teams[team].wins == self.teams[other].wins
                        && self.teams[team].points < self.teams[other].points)
                {
                    position += 1;
                } else if self.teams[team].wins == self.teams[other].wins
                    && self.teams[team].points == self.teams[other].points
                {
                    self.teams[team].points += 10;
                }
            }
            standings[position] = team;
        }
        for team in 0..self.teams.len() {
            if !standings.contains(&team)
                && let Some(empty) = standings.iter_mut().find(|place| **place == usize::MAX)
            {
                *empty = team;
            }
        }
        standings
    }

    fn rand8(&mut self) -> i32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random % 8) as i32
    }
}

#[derive(Clone)]
struct UiTexture {
    handle: TextureHandle,
    logical_size: Vec2,
}

impl UiTexture {
    fn id(&self) -> egui::TextureId {
        self.handle.id()
    }

    fn size_vec2(&self) -> Vec2 {
        self.logical_size
    }
}

struct LoadedColorImage {
    image: egui::ColorImage,
    logical_size: [usize; 2],
}

struct CardTextures {
    big: UiTexture,
    small: UiTexture,
}

struct StoryPage {
    art: [Option<UiTexture>; 4],
    text: String,
    sound: Option<AudioClip>,
    duration: Duration,
}

struct UiTextures {
    main_background: Vec<UiTexture>,
    logo: Vec<UiTexture>,
    save_background: Vec<UiTexture>,
    empty_slot: UiTexture,
    back: UiTexture,
    back_hover: UiTexture,
    options_background: Vec<UiTexture>,
    option_bar: UiTexture,
    quidditch_background: Vec<UiTexture>,
    broomstick_practice_locked: UiTexture,
    broomstick_practice: UiTexture,
    quidditch_league_locked: UiTexture,
    quidditch_league: UiTexture,
    quidditch_back: UiTexture,
    quidditch_back_hover: UiTexture,
    quidditch_team_logos: [[UiTexture; 3]; 4],
    quidditch_vs: UiTexture,
    quidditch_vs_small: UiTexture,
    story_background: Vec<UiTexture>,
    report_background: Vec<UiTexture>,
    report_badges: [UiTexture; 3],
    report_sand: [UiTexture; 4],
    report_buttons: [[UiTexture; 2]; 3],
    folio_background: Vec<UiTexture>,
    folio_harry_background: Vec<UiTexture>,
    folio_cards: HashMap<i32, CardTextures>,
    folio_missing_big: UiTexture,
    folio_missing_small: UiTexture,
    folio_right: UiTexture,
    folio_right_hover: UiTexture,
    hud_health_full: UiTexture,
    hud_health_empty: UiTexture,
    hud_counters: [UiTexture; 4],
    hud_bean_piles: [UiTexture; 4],
    hud_timer_full: UiTexture,
    hud_timer_empty: UiTexture,
    hud_enemy_empty: UiTexture,
    hud_enemy_voldemort: UiTexture,
    hud_enemy_peeves: UiTexture,
    hud_enemy_malfoy: UiTexture,
    hud_enemy_fluffy_awake: UiTexture,
    hud_enemy_fluffy_asleep: UiTexture,
    hud_game_bar: UiTexture,
    hud_game_bar_tip: UiTexture,
    hud_game_closed_hand: UiTexture,
    hud_game_closed_hand_key: UiTexture,
    hud_game_closed_hand_snitch: UiTexture,
    hud_game_half_open_hand: UiTexture,
    hud_game_open_hand: UiTexture,
    hud_game_key: UiTexture,
    hud_game_snitch: UiTexture,
    letter: [UiTexture; 2],
    slider_track: UiTexture,
    slider_knob: UiTexture,
    checkbox_off: UiTexture,
    checkbox_on: UiTexture,
}

struct OptionValues {
    mouse_speed: f32,
    music_volume: f32,
    sound_volume: f32,
    auto_jump: bool,
    invert_broom: bool,
}

pub(crate) struct GameUi {
    context: egui::Context,
    open: bool,
    startup: bool,
    page: Page,
    options_return: Page,
    confirm_exit: bool,
    confirm_quit_game: bool,
    confirm_replace: bool,
    selected_slot: Option<usize>,
    action: Option<Action>,
    save_slots: [bool; 6],
    save_slot_textures: [Option<UiTexture>; 6],
    labels: Labels,
    option_labels: OptionLabels,
    options: OptionValues,
    graphics: GraphicsSettings,
    gameplay: GameplaySettings,
    open_combo: Option<usize>,
    game_root: PathBuf,
    settings: GameSettings,
    quidditch_unlocked: u8,
    quidditch: QuidditchLeague,
    player: PlayerUiState,
    player_seen: bool,
    hud_until: [Option<Instant>; 4],
    folio_page: usize,
    selected_card: Option<i32>,
    story_pages: Vec<StoryPage>,
    story_page: usize,
    story_index: Option<i32>,
    story_slot: Option<u32>,
    story_event: Option<String>,
    story_sound_at: Option<Instant>,
    story_deadline: Option<Instant>,
    card_descriptions: HashMap<i32, String>,
    harry_card_objective: String,
    textures: UiTextures,
}

struct OptionLabels {
    title: String,
    video: String,
    controls: String,
    resolution: String,
    color_depth: String,
    brightness: String,
    mouse_speed: String,
    detail: [String; 5],
    audio: String,
    music_volume: String,
    sound_volume: String,
    keys: [String; 8],
    auto_jump: String,
    invert_broom: String,
    broomstick_practice: String,
    quidditch_league: String,
    quidditch_instructions_title: String,
    quidditch_instructions: String,
    quidditch_round: String,
    quidditch_round_results: String,
    quidditch_wins: String,
    quidditch_losses: String,
    quidditch_points: String,
    quidditch_final: String,
    quidditch_final_results: String,
    quidditch_champion: String,
}

struct Labels {
    start: String,
    options: String,
    quidditch: String,
    exit: String,
    select_game: String,
    new_game: String,
    load_game: String,
    replace_game: String,
    confirm_replace: String,
    confirm_exit: String,
    yes: String,
    no: String,
    quit_game: String,
    resume_game: String,
    folio: String,
    confirm_quit_game: String,
}

impl GameUi {
    pub(crate) fn load(
        context: &egui::Context,
        game_root: &Path,
        map: &Path,
        settings: &GameSettings,
        save_dir: &Path,
        options: OptionsState,
    ) -> Result<Self> {
        let mut packages = PackageStore::scan_game_root(game_root, settings)?;
        let textures = UiTextures {
            main_background: (1..=6)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("MenuArt.MoonTitle{index}"),
                        false,
                    )
                })
                .collect::<Result<_>>()?,
            save_background: (1..=6)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("HPMenu.Icons.FESaveBackTexture{index}"),
                        false,
                    )
                })
                .collect::<Result<_>>()?,
            empty_slot: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.SaveSlotEmptyTexture",
                true,
            )?,
            back: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FELeftReturnUpIcon",
                true,
            )?,
            back_hover: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FELeftReturnOverIcon",
                true,
            )?,
            options_background: load_options_background(context, &mut packages)?,
            option_bar: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FEOverOption3Texture",
                true,
            )?,
            quidditch_background: (1..=6)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("HPMenu.Icons.FEQuidBackTexture{index}"),
                        false,
                    )
                })
                .collect::<Result<_>>()?,
            broomstick_practice_locked: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.BroomstickPracticeLockedTexture",
                true,
            )?,
            broomstick_practice: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.BroomstickPracticeTexture",
                true,
            )?,
            quidditch_league_locked: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.QuidLeagueLockedTexture",
                true,
            )?,
            quidditch_league: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.QuidLeagueTexture",
                true,
            )?,
            quidditch_back: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FELeftArrowUpIcon",
                true,
            )?,
            quidditch_back_hover: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FELeftArrowOverIcon",
                true,
            )?,
            quidditch_team_logos: [
                [
                    load_texture(context, &mut packages, "HPMenu.Icons.FEGrifLogoMed", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FEGrifLogoSmall", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FEGrifLogoTiny", true)?,
                ],
                [
                    load_texture(context, &mut packages, "HPMenu.Icons.FERaveLogoMed", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FERaveLogoSmall", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FERaveLogoTiny", true)?,
                ],
                [
                    load_texture(context, &mut packages, "HPMenu.Icons.FEHuffLogoMed", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FEHuffLogoSmall", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FEHuffLogoTiny", true)?,
                ],
                [
                    load_texture(context, &mut packages, "HPMenu.Icons.FESlytLogoMed", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FESlytLogoSmall", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.FESlytLogoTiny", true)?,
                ],
            ],
            quidditch_vs: load_texture(context, &mut packages, "HPMenu.Icons.FEVSTexture", true)?,
            quidditch_vs_small: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FESmallVSTexture",
                true,
            )?,
            story_background: (1..=6)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("HPMenu.Icons.HPStoryTextureBackground{index}"),
                        false,
                    )
                })
                .collect::<Result<_>>()?,
            report_background: (1..=6)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("HPMenu.Icons.FEReportBackTexture{index}"),
                        false,
                    )
                })
                .collect::<Result<_>>()?,
            report_badges: [
                load_texture(
                    context,
                    &mut packages,
                    "HPMenu.Icons.BeanBadgeTexture",
                    true,
                )?,
                load_texture(
                    context,
                    &mut packages,
                    "HPMenu.Icons.CardBadgeTexture",
                    true,
                )?,
                load_texture(
                    context,
                    &mut packages,
                    "HPMenu.Icons.PointBadgeTexture",
                    true,
                )?,
            ],
            report_sand: [
                load_texture(
                    context,
                    &mut packages,
                    "HPMenu.Icons.BookReportBlueSand",
                    true,
                )?,
                load_texture(
                    context,
                    &mut packages,
                    "HPMenu.Icons.BookReportYellowSand",
                    true,
                )?,
                load_texture(
                    context,
                    &mut packages,
                    "HPMenu.Icons.BookReportGreenSand",
                    true,
                )?,
                load_texture(
                    context,
                    &mut packages,
                    "HPMenu.Icons.BookReportRedSand",
                    true,
                )?,
            ],
            report_buttons: [
                [
                    load_texture(context, &mut packages, "HPMenu.Icons.BlueUpTexture", true)?,
                    load_texture(context, &mut packages, "HPMenu.Icons.BlueOverTexture", true)?,
                ],
                [
                    load_texture(context, &mut packages, "HPMenu.Icons.GreenUpTexture", true)?,
                    load_texture(
                        context,
                        &mut packages,
                        "HPMenu.Icons.GreenOverTexture",
                        true,
                    )?,
                ],
                [
                    load_texture(context, &mut packages, "HPMenu.Icons.PurpleUpTexture", true)?,
                    load_texture(
                        context,
                        &mut packages,
                        "HPMenu.Icons.PurpleOverTexture",
                        true,
                    )?,
                ],
            ],
            folio_background: (1..=6)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("HPMenu.Icons.FEFolioBackTexture{index}"),
                        false,
                    )
                })
                .collect::<Result<_>>()?,
            folio_harry_background: (1..=6)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("HPMenu.Icons.FEFolioHarryTexture{index}"),
                        false,
                    )
                })
                .collect::<Result<_>>()?,
            folio_cards: WIZARD_CARDS
                .iter()
                .map(|(id, name, _)| {
                    Ok((
                        *id,
                        CardTextures {
                            big: load_texture(
                                context,
                                &mut packages,
                                &format!("HPMenu.Icons.WizCard{name}BigTexture"),
                                true,
                            )?,
                            small: load_texture(
                                context,
                                &mut packages,
                                &format!("HPMenu.Icons.WizCard{name}SmallTexture"),
                                true,
                            )?,
                        },
                    ))
                })
                .collect::<Result<_>>()?,
            folio_missing_big: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.WizCardMissingBigTexture",
                true,
            )?,
            folio_missing_small: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.WizCardMissingSmallTexture",
                true,
            )?,
            folio_right: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FERightArrowUpIcon",
                true,
            )?,
            folio_right_hover: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FERightArrowOverIcon",
                true,
            )?,
            hud_health_full: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.HarryBarFull",
                true,
            )?,
            hud_health_empty: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.HarryBarEmpty",
                true,
            )?,
            hud_counters: [
                load_texture(context, &mut packages, "HPMenu.Icons.FireSeedIcon", true)?,
                load_texture(context, &mut packages, "HPMenu.Icons.StarIcon", true)?,
                load_texture(context, &mut packages, "HPMenu.Icons.pointsIcon", true)?,
                load_texture(context, &mut packages, "HPMenu.Icons.beancounter", true)?,
            ],
            hud_bean_piles: [
                load_texture(context, &mut packages, "HPMenu.Icons.beans1", true)?,
                load_texture(context, &mut packages, "HPMenu.Icons.beans2", true)?,
                load_texture(context, &mut packages, "HPMenu.Icons.beans3", true)?,
                load_texture(context, &mut packages, "HPMenu.Icons.beans4", true)?,
            ],
            hud_timer_full: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.TimerBarFull",
                true,
            )?,
            hud_timer_empty: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.TimerBarEmpty",
                true,
            )?,
            hud_enemy_empty: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.EnemyBarEmpty",
                true,
            )?,
            hud_enemy_voldemort: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.VoldemortHead",
                true,
            )?,
            hud_enemy_peeves: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.PeevesHead",
                true,
            )?,
            hud_enemy_malfoy: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.MalfoyHead",
                true,
            )?,
            hud_enemy_fluffy_awake: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FluffyHeadMAwake",
                true,
            )?,
            hud_enemy_fluffy_asleep: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FluffyHeadMAsleep",
                true,
            )?,
            hud_game_bar: load_texture(context, &mut packages, "HPBase.Icons.HandBar", true)?,
            hud_game_bar_tip: load_texture(context, &mut packages, "HPBase.Icons.BarTip", true)?,
            hud_game_closed_hand: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.ClosedHand",
                true,
            )?,
            hud_game_closed_hand_key: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.ClosedHandKey",
                true,
            )?,
            hud_game_closed_hand_snitch: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.ClosedHandSnitch",
                true,
            )?,
            hud_game_half_open_hand: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.HalfOpenHand",
                true,
            )?,
            hud_game_open_hand: load_texture(
                context,
                &mut packages,
                "HPBase.Icons.OpenHand",
                true,
            )?,
            hud_game_key: load_texture(context, &mut packages, "HPBase.Icons.Key", true)?,
            hud_game_snitch: load_texture(context, &mut packages, "HPBase.Icons.Snitch", true)?,
            letter: [
                load_texture(context, &mut packages, "HPMenu.Icons.hedLetter1", true)?,
                load_texture(context, &mut packages, "HPMenu.Icons.hedLetter2", true)?,
            ],
            slider_track: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FEOverSliderTexture",
                true,
            )?,
            slider_knob: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FESliderKnobTexture",
                true,
            )?,
            checkbox_off: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FEOptionTickUncheckedTex",
                true,
            )?,
            checkbox_on: load_texture(
                context,
                &mut packages,
                "HPMenu.Icons.FEOptionTickCheckedTex",
                true,
            )?,
            logo: (1..=2)
                .map(|index| {
                    load_texture(
                        context,
                        &mut packages,
                        &format!("MenuArt.Logo{index}"),
                        true,
                    )
                })
                .collect::<Result<_>>()?,
        };
        let story_pages = load_story_pages(context, &mut packages, STORY_BOOKS[3])?;
        let localized = |key: &str| -> Result<String> {
            let value = packages.localize("HPMenu", "text", key);
            if value.is_empty() {
                bail!("HPMenu.int is missing [text] {key}");
            }
            Ok(value)
        };
        let labels = Labels {
            start: localized("main_menu_03")?,
            options: localized("main_menu_04")?,
            quidditch: localized("main_menu_05")?,
            exit: localized("main_menu_06")?,
            select_game: localized("select_game_01")?,
            new_game: localized("select_game_02")?,
            load_game: localized("select_game_03")?,
            replace_game: localized("select_game_04")?,
            confirm_replace: localized("select_game_05")?,
            confirm_exit: localized("main_menu_08")?,
            yes: localized("main_menu_09")?,
            no: localized("main_menu_10")?,
            quit_game: localized("report_buttons_04")?,
            resume_game: localized("report_buttons_03")?,
            folio: localized("report_buttons_01")?,
            confirm_quit_game: localized("report_buttons_05")?,
        };
        let pickup = |key: &str| -> Result<String> {
            let value = packages.localize("Pickup", "all", key);
            if value.is_empty() {
                bail!("Pickup.int is missing [all] {key}");
            }
            Ok(value)
        };
        let option_labels = OptionLabels {
            title: localized("options_01")?,
            video: pickup("videoText")?,
            controls: localized("options_16")?,
            resolution: localized("options_02")?,
            color_depth: localized("options_03")?,
            brightness: localized("options_04")?,
            mouse_speed: localized("options_17")?,
            detail: [
                localized("options_06")?,
                localized("options_07")?,
                localized("options_08")?,
                localized("options_10")?,
                localized("options_11")?,
            ],
            audio: localized("options_13")?,
            music_volume: localized("options_14")?,
            sound_volume: localized("options_15")?,
            keys: [
                localized("options_21")?,
                localized("options_22")?,
                localized("options_23")?,
                localized("options_24")?,
                localized("options_25")?,
                localized("options_26")?,
                localized("flying_02")?,
                localized("flying_03")?,
            ],
            auto_jump: pickup("AutoJumpText")?,
            invert_broom: localized("flying_04")?,
            broomstick_practice: localized("quidditch_02")?,
            quidditch_league: localized("quidditch_03")?,
            quidditch_instructions_title: localized("quidditch_07")?,
            quidditch_instructions: localized("quidditch_08")?,
            quidditch_round: localized("quidditch_09")?,
            quidditch_round_results: localized("quidditch_10")?,
            quidditch_wins: localized("quidditch_11")?,
            quidditch_losses: localized("quidditch_12")?,
            quidditch_points: localized("quidditch_13")?,
            quidditch_final: localized("quidditch_14")?,
            quidditch_final_results: localized("quidditch_15")?,
            quidditch_champion: localized("quidditch_16")?,
        };
        let card_descriptions = WIZARD_CARDS
            .iter()
            .map(|(id, _, key)| Ok((*id, localized(key)?)))
            .collect::<Result<_>>()?;
        let harry_card_objective =
            packages.localize("Pickup2", "all", "harry_potter_card_objective");
        let mouse_sensitivity =
            config_value(&packages, "User", "Engine.PlayerPawn", "MouseSensitivity")
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(5.1);
        let graphics = options.graphics;
        let gameplay = options.gameplay;
        let options = OptionValues {
            mouse_speed: ((mouse_sensitivity - 0.2) / 9.8).clamp(0.0, 1.0),
            music_volume: options.music_volume,
            sound_volume: options.sound_volume,
            auto_jump: config_bool(&packages, "User", "Engine.PlayerPawn", "bAutoJump"),
            invert_broom: config_bool(&packages, "User", "HPBase.baseHarry", "bInvertBroomPitch"),
        };
        let save_slots = std::array::from_fn(|slot| {
            fs::metadata(save_dir.join(format!("save{slot}.usa")))
                .is_ok_and(|metadata| metadata.is_file())
        });
        let save_slot_textures = std::array::from_fn(|slot| {
            save_slots[slot]
                .then(|| load_save_thumbnail(context, game_root, save_dir, slot))
                .flatten()
        });
        let mut quidditch_unlocked = quidditch_unlock(&packages);
        let misplaced_quidditch_unlocked = quidditch_unlock(&PackageStore::scan_game_root(
            game_root,
            &settings.with_dir(save_dir),
        )?);
        if misplaced_quidditch_unlocked > quidditch_unlocked {
            quidditch_unlocked = misplaced_quidditch_unlocked;
            save_quidditch_unlock(&packages, quidditch_unlocked)?;
        }
        let startup = is_startup_map(map);
        Ok(Self {
            context: context.clone(),
            open: startup,
            startup,
            page: Page::Main,
            options_return: Page::Main,
            confirm_exit: false,
            confirm_quit_game: false,
            confirm_replace: false,
            selected_slot: None,
            action: None,
            save_slots,
            save_slot_textures,
            labels,
            option_labels,
            options,
            graphics,
            gameplay,
            open_combo: None,
            game_root: game_root.to_path_buf(),
            settings: settings.clone(),
            quidditch_unlocked,
            quidditch: QuidditchLeague::default(),
            player: PlayerUiState::default(),
            player_seen: false,
            hud_until: [None; 4],
            folio_page: 0,
            selected_card: None,
            story_pages,
            story_page: 0,
            story_index: None,
            story_slot: None,
            story_event: None,
            story_sound_at: None,
            story_deadline: None,
            card_descriptions,
            harry_card_objective,
            textures,
        })
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn take_action(&mut self) -> Option<Action> {
        self.action.take()
    }

    pub(crate) fn open_pause(&mut self) {
        if !self.startup {
            self.open = true;
            self.page = Page::Report;
            self.options_return = Page::Report;
        }
    }

    pub(crate) fn escape(&mut self) -> bool {
        self.confirm_exit = false;
        self.confirm_quit_game = false;
        if matches!(self.page, Page::Graphics | Page::Gameplay) {
            let action = match self.page {
                Page::Graphics => Action::SaveGraphics(self.graphics),
                Page::Gameplay => Action::SaveGameplay(self.gameplay),
                _ => unreachable!(),
            };
            self.page = Page::Options;
            self.open_combo = None;
            self.action = Some(action);
            return false;
        }
        if !self.startup {
            if self.page == Page::StoryBook {
                return false;
            }
            self.open = false;
            return true;
        }
        self.story_deadline = None;
        self.story_sound_at = None;
        self.story_slot = None;
        self.story_event = None;
        self.page = Page::Main;
        self.open_combo = None;
        false
    }

    pub(crate) fn pauses_game(&self) -> bool {
        self.open && !self.startup
    }

    pub(crate) fn set_player_state(&mut self, player: PlayerUiState) {
        if self.player_seen {
            for (index, changed) in changed_hud_counters(&self.player, &player)
                .into_iter()
                .enumerate()
            {
                if changed {
                    self.hud_until[index] = Some(Instant::now() + Duration::from_secs(5));
                }
            }
        }
        self.player = player;
        self.player_seen = true;
    }

    pub(crate) fn set_graphics_settings(&mut self, settings: GraphicsSettings) {
        self.graphics = settings;
    }

    pub(crate) fn unlock_quidditch(&mut self, level: u8) -> Result<()> {
        let level = level.min(2);
        if level <= self.quidditch_unlocked {
            return Ok(());
        }
        save_quidditch_unlock(
            &PackageStore::scan_game_root(&self.game_root, &self.settings)?,
            level,
        )?;
        self.quidditch_unlocked = level;
        Ok(())
    }

    pub(crate) fn session(&self) -> QuidditchLeague {
        self.quidditch.clone()
    }

    pub(crate) fn restore_session(&mut self, session: QuidditchLeague) {
        self.quidditch = session;
    }

    pub(crate) fn finish_quidditch_match(&mut self, team0_score: i32, opponent_score: i32) {
        self.quidditch.finish(team0_score, opponent_score);
        self.open = true;
        self.page = Page::Quidditch;
    }

    pub(crate) fn ui(&mut self, context: &egui::Context) {
        if !self.open {
            if !self.startup {
                self.hud(context);
                self.letter(context);
            }
            return;
        }
        let screen = context.content_rect();
        let scale = (screen.width() / REFERENCE_SIZE.x)
            .min(screen.height() / REFERENCE_SIZE.y)
            .max(0.01);
        let canvas = Rect::from_center_size(screen.center(), REFERENCE_SIZE * scale);
        let painter = context.layer_painter(LayerId::new(Order::Background, Id::unique("game ui")));
        painter.rect_filled(screen, 0.0, Color32::BLACK);
        let painter = painter.with_clip_rect(canvas);
        let background = match self.page {
            Page::Slots => &self.textures.save_background,
            Page::Options => &self.textures.options_background,
            Page::Graphics => &self.textures.options_background,
            Page::Gameplay => &self.textures.options_background,
            Page::Quidditch => &self.textures.quidditch_background,
            Page::Report => &self.textures.report_background,
            Page::Folio if self.folio_page == 6 => &self.textures.folio_harry_background,
            Page::Folio => &self.textures.folio_background,
            Page::StoryBook => &self.textures.story_background,
            Page::Main => &self.textures.main_background,
        };
        for (index, texture) in background.iter().enumerate() {
            let x = (index % 3) as f32 * 256.0;
            let y = (index / 3) as f32 * 256.0;
            draw_texture(&painter, canvas.min, scale, texture, Pos2::new(x, y));
        }
        if self.page == Page::Main {
            for (index, texture) in self.textures.logo.iter().enumerate() {
                draw_texture(
                    &painter,
                    canvas.min,
                    scale,
                    texture,
                    Pos2::new(74.0 + index as f32 * 256.0, 243.0),
                );
            }
        }

        egui::Area::new(Id::unique("game ui controls"))
            .fixed_pos(canvas.min)
            .order(Order::Middle)
            .show(context, |ui| {
                ui.set_min_size(canvas.size());
                match self.page {
                    Page::Main => self.main_page(ui, scale),
                    Page::Slots => self.slot_page(ui, scale),
                    Page::Options => self.options_page(ui, scale),
                    Page::Graphics => self.graphics_page(ui, scale),
                    Page::Gameplay => self.gameplay_page(ui, scale),
                    Page::Quidditch => self.quidditch_page(ui, scale),
                    Page::Report => self.report_page(ui, scale),
                    Page::Folio => self.folio_page(ui, scale),
                    Page::StoryBook => self.storybook_page(ui, scale),
                }
                if self.confirm_exit {
                    self.exit_confirmation(ui, scale);
                }
                if self.confirm_replace {
                    self.replace_confirmation(ui, scale);
                }
                if self.confirm_quit_game {
                    self.quit_game_confirmation(ui, scale);
                }
            });
    }

    fn hud(&self, context: &egui::Context) {
        let screen = context.content_rect();
        let scale = (screen.width() / REFERENCE_SIZE.x)
            .min(screen.height() / REFERENCE_SIZE.y)
            .max(0.01);
        let canvas = Rect::from_center_size(screen.center(), REFERENCE_SIZE * scale);
        let painter = context.layer_painter(LayerId::new(Order::Middle, Id::unique("game hud")));
        draw_texture(
            &painter,
            canvas.min,
            scale,
            &self.textures.hud_health_full,
            Pos2::ZERO,
        );
        let empty_height = self.textures.hud_health_empty.size_vec2().y
            * (1.0 - self.player.health.clamp(0.0, 1.0));
        if empty_height > 0.0 {
            let texture_height = self.textures.hud_health_empty.size_vec2().y;
            painter.image(
                self.textures.hud_health_empty.id(),
                Rect::from_min_size(
                    canvas.min,
                    Vec2::new(self.textures.hud_health_empty.size_vec2().x, empty_height) * scale,
                ),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, empty_height / texture_height)),
                Color32::WHITE,
            );
        }

        let now = Instant::now();
        let values = [
            self.player.fire_seeds,
            self.player.stars,
            self.player.house_points_harry,
            self.player.beans,
        ];
        for (index, (x, value)) in [160.0, 320.0, 480.0, 480.0]
            .into_iter()
            .zip(values)
            .enumerate()
        {
            if !self.hud_until[index].is_some_and(|until| until > now) {
                continue;
            }
            let texture = &self.textures.hud_counters[index];
            draw_texture(&painter, canvas.min, scale, texture, Pos2::new(x, 4.0));
            painter.text(
                canvas.min
                    + (Vec2::new(x, 4.0) + hud_counter_text_offset(texture.size_vec2(), value))
                        * scale,
                Align2::LEFT_TOP,
                value.to_string(),
                FontId::proportional(14.0 * scale),
                Color32::BLACK,
            );
            if index == 3 {
                let mut remaining = value.min(15) - 3;
                for pile in &self.textures.hud_bean_piles {
                    if remaining <= 0 {
                        break;
                    }
                    draw_texture(&painter, canvas.min, scale, pile, Pos2::new(x, 4.0));
                    remaining -= 3;
                }
            }
        }
        if let Some(remaining) = self.player.countdown {
            draw_countdown(
                &painter,
                canvas.min,
                scale,
                &self.textures.hud_timer_empty,
                &self.textures.hud_timer_full,
                remaining,
            );
        }
        if let Some(boss) = &self.player.boss_health {
            draw_boss_health(&painter, canvas, &self.textures, boss);
        }
        if let Some(warning) = &self.player.warning
            && warning.visible
        {
            let mut font_size = 18.0;
            let mut galley = painter.layout_no_wrap(
                warning.text.clone(),
                FontId::proportional(font_size * scale),
                Color32::WHITE,
            );
            for smaller in [14.0, 12.0] {
                if galley.size().x <= (REFERENCE_SIZE.x - 32.0) * scale {
                    break;
                }
                font_size = smaller;
                galley = painter.layout_no_wrap(
                    warning.text.clone(),
                    FontId::proportional(font_size * scale),
                    Color32::WHITE,
                );
            }
            let text = Pos2::new(
                canvas.center().x - galley.size().x * 0.5,
                canvas.min.y + 16.0 * scale,
            );
            painter.rect_filled(
                Rect::from_min_size(
                    text - Vec2::splat(8.0 * scale),
                    galley.size() + Vec2::splat(16.0 * scale),
                ),
                0.0,
                Color32::from_black_alpha(128),
            );
            painter.galley(text, galley, Color32::WHITE);
        }
        if let Some(game) = self.player.hud_game {
            let x = (REFERENCE_SIZE.x - self.textures.hud_game_bar.size_vec2().x) * 0.5;
            let y = REFERENCE_SIZE.y - 64.0;
            draw_texture(
                &painter,
                canvas.min,
                scale,
                &self.textures.hud_game_bar,
                Pos2::new(x, y),
            );
            draw_texture(
                &painter,
                canvas.min,
                scale,
                &self.textures.hud_game_bar_tip,
                Pos2::new(x + self.textures.hud_game_bar.size_vec2().x, y),
            );
            let hand = if game.grabbed {
                match game.kind {
                    HudGameKind::Quidditch => &self.textures.hud_game_closed_hand_snitch,
                    HudGameKind::FlyingKeys => &self.textures.hud_game_closed_hand_key,
                }
            } else if game.grab_time > 0.0 {
                &self.textures.hud_game_closed_hand
            } else if game.target_position < game.catch_position {
                &self.textures.hud_game_open_hand
            } else {
                &self.textures.hud_game_half_open_hand
            };
            draw_texture(
                &painter,
                canvas.min,
                scale,
                hand,
                Pos2::new(x - 92.0, y - 11.0),
            );
            if !game.grabbed {
                let target = match game.kind {
                    HudGameKind::Quidditch => &self.textures.hud_game_snitch,
                    HudGameKind::FlyingKeys => &self.textures.hud_game_key,
                };
                draw_texture(
                    &painter,
                    canvas.min,
                    scale,
                    target,
                    Pos2::new(x + game.target_position as f32 - 64.0, y),
                );
            }
        }
    }

    fn letter(&self, context: &egui::Context) {
        let Some(text) = &self.player.letter else {
            return;
        };
        let screen = context.content_rect();
        let scale = (screen.width() / REFERENCE_SIZE.x)
            .min(screen.height() / REFERENCE_SIZE.y)
            .max(0.01);
        let canvas = Rect::from_center_size(screen.center(), REFERENCE_SIZE * scale);
        let painter = context.layer_painter(LayerId::new(Order::Foreground, Id::unique("letter")));
        for (index, texture) in self.textures.letter.iter().enumerate() {
            draw_texture(
                &painter,
                canvas.min,
                scale,
                texture,
                Pos2::new(64.0 + index as f32 * 256.0, 112.0),
            );
        }
        let galley = painter.layout(
            text.clone(),
            FontId::proportional(14.0 * scale),
            Color32::BLACK,
            354.0 * scale,
        );
        painter.galley(
            canvas.min + Vec2::new(144.0, 212.0) * scale,
            galley,
            Color32::BLACK,
        );
    }

    fn main_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        let choices = [
            (self.labels.start.clone(), Page::Slots),
            (self.labels.options.clone(), Page::Options),
            (self.labels.quidditch.clone(), Page::Quidditch),
        ];
        for (index, (label, page)) in choices.into_iter().enumerate() {
            if menu_button(ui, scale, 265.0, 360.0 + index as f32 * 22.0, &label) {
                if page == Page::Options {
                    self.options_return = Page::Main;
                }
                self.page = page;
            }
        }
        if menu_button(ui, scale, 265.0, 426.0, &self.labels.exit) {
            self.confirm_exit = true;
        }
    }

    fn start_new_game_story(&mut self, slot: u32) {
        if self.gameplay.skip_intro {
            self.action = Some(Action::NewGame(slot));
            return;
        }
        self.story_page = 0;
        self.story_index = None;
        self.story_slot = Some(slot);
        self.story_event = None;
        self.page = Page::StoryBook;
        let page = &self.story_pages[0];
        (self.story_sound_at, self.story_deadline) = story_timing(Instant::now(), page.duration);
    }

    pub(crate) fn start_storybook_interlude(
        &mut self,
        story: i32,
        event_when_done: String,
    ) -> Result<()> {
        let Some(pages) = usize::try_from(story)
            .ok()
            .and_then(|story| STORY_BOOKS.get(story))
        else {
            bail!("story book interlude {story} is outside the shipped 0..16 range");
        };
        self.story_page = 0;
        self.story_index = Some(story);
        self.story_slot = None;
        self.story_event = Some(event_when_done);
        if pages.is_empty() {
            self.story_pages.clear();
            self.story_sound_at = None;
            self.story_deadline = None;
            self.open = false;
            self.story_index = None;
            self.action = self.story_event.take().map(Action::DispatchStoryEvent);
            return Ok(());
        }
        let mut packages = PackageStore::scan_game_root(&self.game_root, &self.settings)?;
        self.story_pages = load_story_pages(&self.context, &mut packages, pages)?;
        self.open = true;
        self.page = Page::StoryBook;
        let page = &self.story_pages[0];
        (self.story_sound_at, self.story_deadline) = story_timing(Instant::now(), page.duration);
        Ok(())
    }

    fn advance_story(&mut self) {
        let (advance, add_card) = if self.story_index == Some(6) {
            end_game_story_advance(self.story_page, self.player.beans, self.player.cards)
        } else {
            (1, false)
        };
        self.story_page += advance;
        if add_card {
            self.action = Some(Action::AddCard(100));
        }
        if let Some(page) = self.story_pages.get(self.story_page) {
            (self.story_sound_at, self.story_deadline) =
                story_timing(Instant::now(), page.duration);
        } else if let Some(slot) = self.story_slot.take() {
            self.story_sound_at = None;
            self.story_deadline = None;
            self.action = Some(Action::NewGame(slot));
        } else if let Some(event) = self.story_event.take() {
            self.story_sound_at = None;
            self.story_deadline = None;
            self.story_index = None;
            self.open = false;
            self.action = Some(Action::DispatchStoryEvent(event));
        }
    }

    fn storybook_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        let now = Instant::now();
        if self.story_deadline.is_some_and(|deadline| now >= deadline) {
            self.advance_story();
        } else if self.story_sound_at.is_some_and(|sound_at| now >= sound_at) {
            self.story_sound_at = None;
            self.action = self.story_pages[self.story_page]
                .sound
                .clone()
                .map(Action::PlayUiSound);
        }
        let page = &self.story_pages[self.story_page.min(self.story_pages.len() - 1)];
        for (index, texture) in page.art.iter().enumerate() {
            if let Some(texture) = texture {
                draw_texture(
                    ui.painter(),
                    ui.min_rect().min,
                    scale,
                    texture,
                    Pos2::new(
                        92.0 + (index % 2) as f32 * 256.0,
                        42.0 + (index / 2) as f32 * 256.0,
                    ),
                );
            }
        }
        let galley = ui.painter().layout(
            page.text.clone(),
            FontId::proportional(14.0 * scale),
            Color32::WHITE,
            413.0 * scale,
        );
        ui.painter().galley(
            ui.min_rect().min + Vec2::new(108.0, 381.0) * scale,
            galley,
            Color32::WHITE,
        );
        if self.story_index == Some(16) {
            draw_credits(ui, scale);
        }
    }

    fn slot_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        page_title(ui, scale, 30.0, &self.labels.select_game, Color32::MAGENTA);
        for slot in 0..6 {
            let row = slot / 3;
            let column = slot % 3;
            let kind = if self.save_slots[slot] {
                &self.labels.load_game
            } else {
                &self.labels.new_game
            };
            let x = 78.0 + column as f32 * 174.0;
            let y = 90.0 + row as f32 * 174.0;
            ui.painter().text(
                ui.min_rect().min + Vec2::new(x, y - 24.0) * scale,
                Align2::LEFT_TOP,
                (slot + 1).to_string(),
                FontId::proportional(16.0 * scale),
                Color32::WHITE,
            );
            if textured_button(
                ui,
                scale,
                x,
                y,
                self.save_slot_textures[slot]
                    .as_ref()
                    .unwrap_or(&self.textures.empty_slot),
                self.save_slot_textures[slot]
                    .as_ref()
                    .unwrap_or(&self.textures.empty_slot),
                kind,
            ) {
                if self.save_slots[slot] {
                    self.selected_slot = Some(slot);
                } else {
                    self.start_new_game_story(slot as u32);
                }
            }
        }
        if let Some(slot) = self.selected_slot {
            if menu_button(ui, scale, 170.0, 408.0, &self.labels.load_game) {
                self.action = Some(Action::LoadSave(slot as u32));
            }
            if menu_button(ui, scale, 300.0, 408.0, &self.labels.replace_game) {
                self.confirm_replace = true;
            }
        }
        if textured_button(
            ui,
            scale,
            565.0,
            431.0,
            &self.textures.back,
            &self.textures.back_hover,
            "",
        ) {
            self.page = Page::Main;
            self.selected_slot = None;
        }
    }

    fn options_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        const PURPLE: Color32 = Color32::from_rgb(96, 0, 96);
        const BLUE: Color32 = Color32::from_rgb(20, 60, 210);
        page_title(ui, scale, 27.0, &self.option_labels.title, PURPLE);
        option_text(ui, scale, 374.0, 59.0, &self.option_labels.controls, BLUE);
        option_text(ui, scale, 172.0, 72.0, &self.option_labels.video, BLUE);
        option_label(ui, scale, 45.0, 125.0, "Graphics Settings", PURPLE);
        if option_button(ui, scale, 159.0, 125.0, &self.textures.option_bar, "Open") {
            self.page = Page::Graphics;
            self.open_combo = None;
        }
        option_label(ui, scale, 45.0, 165.0, "Gameplay Tweaks", PURPLE);
        if option_button(ui, scale, 159.0, 165.0, &self.textures.option_bar, "Open") {
            self.page = Page::Gameplay;
        }
        option_label(
            ui,
            scale,
            45.0,
            271.0,
            &self.option_labels.mouse_speed,
            PURPLE,
        );
        if option_slider(
            ui,
            scale,
            159.0,
            271.0,
            &self.textures.slider_track,
            &self.textures.slider_knob,
            &mut self.options.mouse_speed,
        ) {
            self.action = Some(Action::SetMouseSensitivity(
                0.2 + self.options.mouse_speed * 9.8,
            ));
        }
        option_text(
            ui,
            scale,
            159.0,
            298.0,
            &self.option_labels.detail[3],
            PURPLE,
        );
        option_text(
            ui,
            scale,
            293.0,
            298.0,
            &self.option_labels.detail[1],
            PURPLE,
        );
        option_text(ui, scale, 212.0, 326.0, &self.option_labels.audio, BLUE);
        option_label(
            ui,
            scale,
            45.0,
            352.0,
            &self.option_labels.music_volume,
            PURPLE,
        );
        if option_slider(
            ui,
            scale,
            159.0,
            352.0,
            &self.textures.slider_track,
            &self.textures.slider_knob,
            &mut self.options.music_volume,
        ) {
            self.action = Some(Action::SetMusicVolume(
                (self.options.music_volume * 255.0).round() as u8,
            ));
        }
        option_label(
            ui,
            scale,
            45.0,
            389.0,
            &self.option_labels.sound_volume,
            PURPLE,
        );
        if option_slider(
            ui,
            scale,
            159.0,
            389.0,
            &self.textures.slider_track,
            &self.textures.slider_knob,
            &mut self.options.sound_volume,
        ) {
            self.action = Some(Action::SetSoundVolume(
                (self.options.sound_volume * 255.0).round() as u8,
            ));
        }

        let key_values = [
            "W or Up",
            "S or Down",
            "A or Left",
            "D or Right",
            "Space or Right Mouse",
            "Left Mouse or Alt",
            "Z",
            "X",
        ];
        let key_rows = [87.0, 125.0, 165.0, 201.0, 239.0, 279.0, 317.0, 357.0];
        for ((label, value), y) in self.option_labels.keys.iter().zip(key_values).zip(key_rows) {
            let _ = option_button(ui, scale, 329.0, y, &self.textures.option_bar, value);
            option_label(ui, scale, 484.0, y, label, PURPLE);
        }
        if option_checkbox(
            ui,
            scale,
            329.0,
            397.0,
            &self.textures.checkbox_off,
            &self.textures.checkbox_on,
            &self.option_labels.auto_jump,
            PURPLE,
            self.options.auto_jump,
        ) {
            self.options.auto_jump = !self.options.auto_jump;
            self.action = Some(Action::SetAutoJump(self.options.auto_jump));
        }
        if option_checkbox(
            ui,
            scale,
            329.0,
            417.0,
            &self.textures.checkbox_off,
            &self.textures.checkbox_on,
            &self.option_labels.invert_broom,
            PURPLE,
            self.options.invert_broom,
        ) {
            self.options.invert_broom = !self.options.invert_broom;
            self.action = Some(Action::SetInvertBroom(self.options.invert_broom));
        }
        if textured_button(
            ui,
            scale,
            565.0,
            431.0,
            &self.textures.back,
            &self.textures.back_hover,
            "",
        ) {
            self.page = self.options_return;
            self.open_combo = None;
        }
    }

    fn graphics_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        const GOLD: Color32 = Color32::from_rgb(221, 190, 91);
        const LABEL: Color32 = Color32::from_rgb(236, 217, 156);
        const SLIDER_WIDTH: f32 = 245.0;
        let panel = scaled_rect(ui.min_rect().min, scale, 25.0, 39.0, 590.0, 390.0);
        ui.painter().rect_filled(
            panel,
            6.0 * scale,
            Color32::from_rgba_premultiplied(37, 25, 15, 248),
        );
        page_title(ui, scale, 25.0, "Graphics Settings", GOLD);
        option_text(ui, scale, 320.0, 62.0, "Display", GOLD);

        let resolutions = graphics_resolutions(self.graphics.resolution);
        let resolution = resolutions
            .iter()
            .position(|(size, _)| *size == self.graphics.resolution)
            .unwrap_or_default();
        option_label(ui, scale, 72.0, 82.0, &self.option_labels.resolution, LABEL);
        if graphics_button(ui, scale, 205.0, 82.0, 330.0, &resolutions[resolution].1) {
            self.open_combo = (self.open_combo != Some(0)).then_some(0);
        }

        option_label(ui, scale, 72.0, 117.0, "Render Pipeline", LABEL);
        if graphics_button(
            ui,
            scale,
            205.0,
            117.0,
            330.0,
            match self.graphics.renderer.mode {
                RendererMode::Classic => "Classic",
                RendererMode::Modern => "Modern",
            },
        ) {
            self.open_combo = (self.open_combo != Some(1)).then_some(1);
        }

        match self.graphics.renderer.mode {
            RendererMode::Classic => {
                option_label(
                    ui,
                    scale,
                    72.0,
                    152.0,
                    &self.option_labels.color_depth,
                    LABEL,
                );
                if graphics_button(
                    ui,
                    scale,
                    205.0,
                    152.0,
                    330.0,
                    self.graphics.color_depth.label(),
                ) {
                    self.open_combo = (self.open_combo != Some(2)).then_some(2);
                }
                option_label(
                    ui,
                    scale,
                    72.0,
                    199.0,
                    &self.option_labels.brightness,
                    LABEL,
                );
                let mut brightness =
                    ((self.graphics.classic_display.brightness - 0.2) / 0.8).clamp(0.0, 1.0);
                if graphics_slider(
                    ui,
                    scale,
                    205.0,
                    199.0,
                    SLIDER_WIDTH,
                    &self.textures.slider_knob,
                    &mut brightness,
                ) {
                    self.graphics.classic_display.brightness = 0.2 + brightness * 0.8;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if graphics_slider_reset(
                    ui,
                    scale,
                    199.0,
                    self.graphics.classic_display.brightness,
                    LABEL,
                ) {
                    self.graphics.classic_display.brightness =
                        DisplaySettings::for_mode(RendererMode::Classic).brightness;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                option_text(ui, scale, 205.0, 226.0, "Darker", LABEL);
                option_text(ui, scale, 535.0, 226.0, "Brighter", LABEL);
                if option_checkbox(
                    ui,
                    scale,
                    205.0,
                    263.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "CRT Effect",
                    LABEL,
                    self.graphics.renderer.crt_effect,
                ) {
                    self.graphics.renderer.crt_effect = !self.graphics.renderer.crt_effect;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
            }
            RendererMode::Modern => {
                let defaults = DisplaySettings::for_tone_mapper(self.graphics.renderer.tone_mapper);
                option_label(ui, scale, 72.0, 152.0, "Tone Mapper", LABEL);
                if graphics_button(
                    ui,
                    scale,
                    205.0,
                    152.0,
                    330.0,
                    tone_mapper_label(self.graphics.renderer.tone_mapper),
                ) {
                    self.open_combo = (self.open_combo != Some(3)).then_some(3);
                }
                option_label(
                    ui,
                    scale,
                    72.0,
                    194.0,
                    &self.option_labels.brightness,
                    LABEL,
                );
                let mut brightness =
                    ((self.graphics.modern_display().brightness - 0.2) / 0.8).clamp(0.0, 1.0);
                if graphics_slider(
                    ui,
                    scale,
                    205.0,
                    194.0,
                    SLIDER_WIDTH,
                    &self.textures.slider_knob,
                    &mut brightness,
                ) {
                    self.graphics.modern_display_mut().brightness = 0.2 + brightness * 0.8;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if graphics_slider_reset(
                    ui,
                    scale,
                    194.0,
                    self.graphics.modern_display().brightness,
                    LABEL,
                ) {
                    self.graphics.modern_display_mut().brightness = defaults.brightness;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                option_label(ui, scale, 72.0, 236.0, "Contrast", LABEL);
                let mut contrast =
                    ((self.graphics.modern_display().contrast - 0.5) / 1.5).clamp(0.0, 1.0);
                if graphics_slider(
                    ui,
                    scale,
                    205.0,
                    236.0,
                    SLIDER_WIDTH,
                    &self.textures.slider_knob,
                    &mut contrast,
                ) {
                    self.graphics.modern_display_mut().contrast = 0.5 + contrast * 1.5;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if graphics_slider_reset(
                    ui,
                    scale,
                    236.0,
                    self.graphics.modern_display().contrast,
                    LABEL,
                ) {
                    self.graphics.modern_display_mut().contrast = defaults.contrast;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                option_label(ui, scale, 72.0, 278.0, "Ambient Occlusion", LABEL);
                if graphics_button(
                    ui,
                    scale,
                    205.0,
                    278.0,
                    330.0,
                    ambient_occlusion_label(self.graphics.renderer.ambient_occlusion),
                ) {
                    self.open_combo = (self.open_combo != Some(4)).then_some(4);
                }
                option_label(ui, scale, 72.0, 320.0, "Anti-Aliasing", LABEL);
                if graphics_button(
                    ui,
                    scale,
                    205.0,
                    320.0,
                    330.0,
                    self.graphics.renderer.antialiasing.label(),
                ) {
                    self.open_combo = (self.open_combo != Some(5)).then_some(5);
                }
                if option_checkbox(
                    ui,
                    scale,
                    205.0,
                    355.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Fog",
                    LABEL,
                    self.graphics.renderer.volumetric_lighting,
                ) {
                    self.graphics.renderer.volumetric_lighting =
                        !self.graphics.renderer.volumetric_lighting;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    205.0,
                    385.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Pixel Lighting",
                    LABEL,
                    self.graphics.renderer.actor_pixel_lighting,
                ) {
                    self.graphics.renderer.actor_pixel_lighting =
                        !self.graphics.renderer.actor_pixel_lighting;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    365.0,
                    385.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Shadows",
                    LABEL,
                    self.graphics.renderer.actor_shadows,
                ) {
                    self.graphics.renderer.actor_shadows = !self.graphics.renderer.actor_shadows;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    485.0,
                    385.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Bounced Light",
                    LABEL,
                    self.graphics.renderer.global_illumination,
                ) {
                    self.graphics.renderer.global_illumination =
                        !self.graphics.renderer.global_illumination;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    485.0,
                    355.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Window Light",
                    LABEL,
                    self.graphics.renderer.window_light,
                ) {
                    self.graphics.renderer.window_light = !self.graphics.renderer.window_light;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    205.0,
                    410.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Godrays",
                    LABEL,
                    self.graphics.renderer.godrays,
                ) {
                    self.graphics.renderer.godrays = !self.graphics.renderer.godrays;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    345.0,
                    410.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Dust",
                    LABEL,
                    self.graphics.renderer.dust,
                ) {
                    self.graphics.renderer.dust = !self.graphics.renderer.dust;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    485.0,
                    410.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Lamp Glow",
                    LABEL,
                    self.graphics.renderer.lamp_glow,
                ) {
                    self.graphics.renderer.lamp_glow = !self.graphics.renderer.lamp_glow;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
                if option_checkbox(
                    ui,
                    scale,
                    345.0,
                    355.0,
                    &self.textures.checkbox_off,
                    &self.textures.checkbox_on,
                    "Spell Light",
                    LABEL,
                    self.graphics.renderer.spell_light,
                ) {
                    self.graphics.renderer.spell_light = !self.graphics.renderer.spell_light;
                    self.action = Some(Action::ApplyGraphics(self.graphics));
                }
            }
        }

        if textured_button(
            ui,
            scale,
            565.0,
            431.0,
            &self.textures.back,
            &self.textures.back_hover,
            "",
        ) {
            self.page = Page::Options;
            self.open_combo = None;
            self.action = Some(Action::SaveGraphics(self.graphics));
        }

        if let Some(combo) = self.open_combo {
            let (items, selected, y) = match combo {
                0 => (
                    resolutions
                        .iter()
                        .map(|(_, label)| label.clone())
                        .collect::<Vec<_>>(),
                    resolution,
                    100.0,
                ),
                1 => (
                    vec!["Classic".to_owned(), "Modern".to_owned()],
                    usize::from(self.graphics.renderer.mode == RendererMode::Modern),
                    135.0,
                ),
                2 => (
                    vec!["32 Bit".to_owned(), "16 Bit (Emulated)".to_owned()],
                    usize::from(self.graphics.color_depth == ColorDepth::Rgb565),
                    170.0,
                ),
                3 => (
                    vec!["AgX".to_owned(), "Reinhard".to_owned(), "ACES".to_owned()],
                    match self.graphics.renderer.tone_mapper {
                        ToneMapper::AgX => 0,
                        ToneMapper::Reinhard => 1,
                        ToneMapper::Aces => 2,
                    },
                    170.0,
                ),
                4 => (
                    vec!["Off".to_owned(), "SSAO".to_owned(), "XeGTAO".to_owned()],
                    match self.graphics.renderer.ambient_occlusion {
                        AmbientOcclusion::Off => 0,
                        AmbientOcclusion::Ssao => 1,
                        AmbientOcclusion::XeGtao => 2,
                    },
                    296.0,
                ),
                5 => (
                    vec!["Off".to_owned(), "FXAA".to_owned(), "SMAA".to_owned()],
                    match self.graphics.renderer.antialiasing {
                        Antialiasing::Off => 0,
                        Antialiasing::Fxaa => 1,
                        Antialiasing::Smaa => 2,
                    },
                    338.0,
                ),
                _ => unreachable!(),
            };
            if let Some(selection) =
                graphics_combo_list(ui, scale, 205.0, y, 330.0, &items, selected)
            {
                match combo {
                    0 => self.graphics.resolution = resolutions[selection].0,
                    1 => {
                        self.graphics.renderer.mode =
                            [RendererMode::Classic, RendererMode::Modern][selection]
                    }
                    2 => {
                        self.graphics.color_depth =
                            [ColorDepth::TrueColor, ColorDepth::Rgb565][selection]
                    }
                    3 => {
                        self.graphics.renderer.tone_mapper =
                            [ToneMapper::AgX, ToneMapper::Reinhard, ToneMapper::Aces][selection]
                    }
                    4 => {
                        self.graphics.renderer.ambient_occlusion = [
                            AmbientOcclusion::Off,
                            AmbientOcclusion::Ssao,
                            AmbientOcclusion::XeGtao,
                        ][selection]
                    }
                    5 => {
                        self.graphics.renderer.antialiasing =
                            [Antialiasing::Off, Antialiasing::Fxaa, Antialiasing::Smaa][selection]
                    }
                    _ => unreachable!(),
                }
                self.open_combo = None;
                self.action = Some(Action::ApplyGraphics(self.graphics));
            }
        }
    }

    fn gameplay_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        const GOLD: Color32 = Color32::from_rgb(221, 190, 91);
        const LABEL: Color32 = Color32::from_rgb(236, 217, 156);
        let panel = scaled_rect(ui.min_rect().min, scale, 25.0, 39.0, 590.0, 390.0);
        ui.painter().rect_filled(
            panel,
            6.0 * scale,
            Color32::from_rgba_premultiplied(37, 25, 15, 248),
        );
        page_title(ui, scale, 25.0, "Gameplay Tweaks", GOLD);

        for (y, label, value) in [
            (110.0, "Skip Intro", &mut self.gameplay.skip_intro),
            (
                170.0,
                "Jump to Skip Cutscenes",
                &mut self.gameplay.jump_skips_cutscenes,
            ),
            (
                230.0,
                "Auto Learn Spells",
                &mut self.gameplay.auto_learn_spells,
            ),
            (
                290.0,
                "Instant Pickup Wizard Cards",
                &mut self.gameplay.instant_pickup_wizard_cards,
            ),
        ] {
            if option_checkbox(
                ui,
                scale,
                120.0,
                y,
                &self.textures.checkbox_off,
                &self.textures.checkbox_on,
                label,
                LABEL,
                *value,
            ) {
                *value = !*value;
            }
        }

        if textured_button(
            ui,
            scale,
            565.0,
            431.0,
            &self.textures.back,
            &self.textures.back_hover,
            "",
        ) {
            self.page = Page::Options;
            self.action = Some(Action::SaveGameplay(self.gameplay));
        }
    }

    fn quidditch_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        match self.quidditch.screen {
            QuidditchScreen::Start => self.quidditch_start(ui, scale),
            QuidditchScreen::Instructions => {
                page_title(
                    ui,
                    scale,
                    85.0,
                    &self.option_labels.quidditch_instructions_title,
                    Color32::WHITE,
                );
                let galley = ui.painter().layout(
                    self.option_labels.quidditch_instructions.clone(),
                    FontId::proportional(16.0 * scale),
                    Color32::WHITE,
                    400.0 * scale,
                );
                ui.painter().galley(
                    ui.min_rect().min + Vec2::new(120.0, 130.0) * scale,
                    galley,
                    Color32::WHITE,
                );
            }
            QuidditchScreen::Matchup => {
                let title = if self.quidditch.finals {
                    self.option_labels.quidditch_final.clone()
                } else {
                    self.option_labels.quidditch_round.replacen(
                        '#',
                        &(self.quidditch.current_game + 1).to_string(),
                        1,
                    )
                };
                page_title(ui, scale, 85.0, &title, Color32::WHITE);
                self.draw_quidditch_matchup(ui, scale);
            }
            QuidditchScreen::Results => {
                let title = format!(
                    "{} {}",
                    self.option_labels.quidditch_round_results,
                    self.quidditch.current_game + 1
                );
                page_title(ui, scale, 85.0, &title, Color32::WHITE);
                self.draw_quidditch_results(ui, scale);
            }
            QuidditchScreen::FinalResults => {
                page_title(
                    ui,
                    scale,
                    85.0,
                    &self.option_labels.quidditch_final_results,
                    Color32::WHITE,
                );
                let fixture = self.quidditch.fixture();
                let score = self.quidditch.scores[self.quidditch.current_game];
                let winner = if score.home > score.visitor {
                    fixture.home
                } else {
                    fixture.visitor
                };
                draw_centered_texture(
                    ui.painter(),
                    ui.min_rect().min,
                    scale,
                    &self.textures.quidditch_team_logos[winner][0],
                    320.0,
                    175.0,
                );
                page_title(
                    ui,
                    scale,
                    240.0,
                    &self.option_labels.quidditch_champion,
                    Color32::WHITE,
                );
                self.draw_quidditch_standings(ui, scale);
            }
        }

        let screen = self.quidditch.screen;
        if screen != QuidditchScreen::Results && screen != QuidditchScreen::FinalResults {
            if textured_button(
                ui,
                scale,
                4.0,
                436.0,
                &self.textures.quidditch_back,
                &self.textures.quidditch_back_hover,
                "",
            ) {
                self.quidditch.screen = match screen {
                    QuidditchScreen::Start => {
                        self.page = Page::Main;
                        QuidditchScreen::Start
                    }
                    QuidditchScreen::Instructions => QuidditchScreen::Start,
                    QuidditchScreen::Matchup if self.quidditch.current_game == 0 => {
                        QuidditchScreen::Start
                    }
                    QuidditchScreen::Matchup => QuidditchScreen::Results,
                    _ => screen,
                };
            }
        }
        if screen != QuidditchScreen::Start {
            let forward_clicked = textured_button(
                ui,
                scale,
                572.0,
                436.0,
                &self.textures.folio_right,
                &self.textures.folio_right_hover,
                "",
            );
            if forward_clicked {
                match screen {
                    QuidditchScreen::Instructions | QuidditchScreen::Results => {
                        self.quidditch.screen = QuidditchScreen::Matchup;
                    }
                    QuidditchScreen::Matchup => {
                        let level = self.quidditch.fixture().level;
                        if level.is_empty() {
                            self.finish_quidditch_match(0, 0);
                        } else {
                            self.action = Some(Action::LoadLevel(level.to_owned()));
                        }
                    }
                    QuidditchScreen::FinalResults => {
                        self.quidditch.screen = QuidditchScreen::Start;
                    }
                    QuidditchScreen::Start => {}
                }
            }
        }
    }

    fn quidditch_start(&mut self, ui: &mut egui::Ui, scale: f32) {
        let practice = if self.quidditch_unlocked >= 1 {
            &self.textures.broomstick_practice
        } else {
            &self.textures.broomstick_practice_locked
        };
        let practice_size = practice.size_vec2();
        if textured_button(
            ui,
            scale,
            192.0 - practice_size.x * 0.5,
            160.0,
            practice,
            practice,
            "",
        ) && self.quidditch_unlocked >= 1
        {
            self.action = Some(Action::LoadLevel("Lev_Tut2.unr".to_owned()));
        }
        let league = if self.quidditch_unlocked >= 2 {
            &self.textures.quidditch_league
        } else {
            &self.textures.quidditch_league_locked
        };
        let league_size = league.size_vec2();
        if textured_button(
            ui,
            scale,
            448.0 - league_size.x * 0.5,
            160.0,
            league,
            league,
            "",
        ) && self.quidditch_unlocked >= 2
        {
            self.quidditch.restart();
        }
        for (x, label) in [
            (192.0, &self.option_labels.broomstick_practice),
            (448.0, &self.option_labels.quidditch_league),
        ] {
            ui.painter().text(
                ui.min_rect().min + Vec2::new(x, 290.0) * scale,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(18.0 * scale),
                Color32::WHITE,
            );
        }
    }

    fn draw_quidditch_matchup(&self, ui: &egui::Ui, scale: f32) {
        let fixture = self.quidditch.fixture();
        for (team, x) in [(fixture.home, 192.0), (fixture.visitor, 448.0)] {
            draw_centered_texture(
                ui.painter(),
                ui.min_rect().min,
                scale,
                &self.textures.quidditch_team_logos[team][0],
                x,
                185.0,
            );
        }
        draw_centered_texture(
            ui.painter(),
            ui.min_rect().min,
            scale,
            &self.textures.quidditch_vs,
            320.0,
            185.0,
        );
        if !self.quidditch.finals {
            for (team, x) in [(fixture.other_home, 192.0), (fixture.other_visitor, 448.0)] {
                draw_centered_texture(
                    ui.painter(),
                    ui.min_rect().min,
                    scale,
                    &self.textures.quidditch_team_logos[team][0],
                    x,
                    335.0,
                );
            }
            draw_centered_texture(
                ui.painter(),
                ui.min_rect().min,
                scale,
                &self.textures.quidditch_vs,
                320.0,
                335.0,
            );
        }
    }

    fn draw_quidditch_results(&mut self, ui: &egui::Ui, scale: f32) {
        let game = self.quidditch.current_game - 1;
        let fixture = QUIDDITCH_FIXTURES[game];
        let score = self.quidditch.scores[game];
        for (team, x, value) in [
            (fixture.home, 192.0, score.home),
            (fixture.visitor, 448.0, score.visitor),
            (fixture.other_home, 192.0, score.other_home),
            (fixture.other_visitor, 448.0, score.other_visitor),
        ] {
            let y = if team == fixture.home || team == fixture.visitor {
                140.0
            } else {
                200.0
            };
            draw_centered_texture(
                ui.painter(),
                ui.min_rect().min,
                scale,
                &self.textures.quidditch_team_logos[team][1],
                x,
                y,
            );
            ui.painter().text(
                ui.min_rect().min + Vec2::new(if x < 320.0 { 246.0 } else { 394.0 }, y) * scale,
                Align2::CENTER_CENTER,
                value,
                FontId::proportional(16.0 * scale),
                Color32::WHITE,
            );
        }
        for y in [140.0, 200.0] {
            draw_centered_texture(
                ui.painter(),
                ui.min_rect().min,
                scale,
                &self.textures.quidditch_vs_small,
                320.0,
                y,
            );
        }
        self.draw_quidditch_standings(ui, scale);
    }

    fn draw_quidditch_standings(&mut self, ui: &egui::Ui, scale: f32) {
        let standings = self.quidditch.sort_teams();
        let origin = ui.min_rect().min;
        ui.painter().line_segment(
            [
                origin + Vec2::new(250.0, 248.0) * scale,
                origin + Vec2::new(490.0, 248.0) * scale,
            ],
            egui::Stroke::new(scale, Color32::WHITE),
        );
        for (x, label) in [
            (370.0, &self.option_labels.quidditch_wins),
            (410.0, &self.option_labels.quidditch_losses),
            (450.0, &self.option_labels.quidditch_points),
        ] {
            ui.painter().text(
                origin + Vec2::new(x, 245.0) * scale,
                Align2::LEFT_TOP,
                label,
                FontId::proportional(12.0 * scale),
                Color32::WHITE,
            );
        }
        for (row, team) in standings.into_iter().enumerate() {
            draw_centered_texture(
                ui.painter(),
                origin,
                scale,
                &self.textures.quidditch_team_logos[team][2],
                192.0,
                285.0 + row as f32 * 35.0,
            );
            for (x, value) in [
                (370.0, self.quidditch.teams[team].wins),
                (410.0, self.quidditch.teams[team].losses),
                (450.0, self.quidditch.teams[team].points),
            ] {
                ui.painter().text(
                    origin + Vec2::new(x, 270.0 + row as f32 * 35.0) * scale,
                    Align2::LEFT_TOP,
                    value,
                    FontId::proportional(12.0 * scale),
                    Color32::WHITE,
                );
            }
        }
    }

    fn report_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        let origin = ui.min_rect().min;
        let points = [
            self.player.house_points_ravenclaw,
            self.player.house_points_hufflepuff,
            self.player.house_points_slytherin,
            self.player.house_points_gryffindor,
        ];
        for (index, points) in points.into_iter().enumerate() {
            let fraction = if self.player.max_points_per_house > 0 {
                (points as f32 / self.player.max_points_per_house as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            draw_report_sand(
                ui.painter(),
                origin,
                scale,
                &self.textures.report_sand[index],
                [87.0, 151.0, 215.0, 280.0][index],
                125.0,
                fraction,
            );
            ui.painter().text(
                origin + Vec2::new([206.0, 270.0, 334.0, 399.0][index], 227.0) * scale,
                Align2::LEFT_TOP,
                points.to_string(),
                FontId::proportional(10.0 * scale),
                Color32::BLACK,
            );
        }
        for (texture, x, text) in [
            (
                &self.textures.report_badges[0],
                31.0,
                self.player.beans.to_string(),
            ),
            (
                &self.textures.report_badges[1],
                246.0,
                format!("{}/25", self.player.cards),
            ),
            (
                &self.textures.report_badges[2],
                466.0,
                self.player.house_points_harry.to_string(),
            ),
        ] {
            draw_texture(ui.painter(), origin, scale, texture, Pos2::new(x, 62.0));
            ui.painter().text(
                origin + Vec2::new(x + 65.0, 141.0) * scale,
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(18.0 * scale),
                Color32::BLACK,
            );
        }
        let buttons = [
            (107.0, 0, self.labels.quit_game.clone()),
            (286.0, 1, self.labels.options.clone()),
            (450.0, 2, self.labels.folio.clone()),
        ];
        for (x, kind, label) in buttons {
            if textured_button(
                ui,
                scale,
                x,
                354.0,
                &self.textures.report_buttons[kind][0],
                &self.textures.report_buttons[kind][1],
                "",
            ) {
                match kind {
                    0 => self.confirm_quit_game = true,
                    1 => {
                        self.options_return = Page::Report;
                        self.page = Page::Options;
                    }
                    2 => {
                        self.folio_page = 0;
                        self.selected_card = None;
                        self.page = Page::Folio;
                    }
                    _ => unreachable!(),
                }
            }
            ui.painter().text(
                origin + Vec2::new(x + 32.0, 426.0) * scale,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(16.0 * scale),
                Color32::from_rgb(215, 0, 215),
            );
        }
        let card_badge = scaled_rect(origin, scale, 246.0, 62.0, 128.0, 128.0);
        if ui
            .interact(card_badge, Id::unique("report card badge"), Sense::click())
            .clicked()
        {
            self.folio_page = 0;
            self.selected_card = None;
            self.page = Page::Folio;
        }
        let resume = scaled_rect(origin, scale, 485.0, 0.0, 100.0, 120.0);
        let response = ui.interact(resume, Id::unique("resume game"), Sense::click());
        ui.painter().text(
            resume.center(),
            Align2::CENTER_CENTER,
            &self.labels.resume_game,
            FontId::proportional(16.0 * scale),
            if response.hovered() {
                Color32::WHITE
            } else {
                Color32::from_rgb(215, 0, 215)
            },
        );
        if response.clicked() {
            self.open = false;
            self.action = Some(Action::Resume);
        }
    }

    fn folio_page(&mut self, ui: &mut egui::Ui, scale: f32) {
        let origin = ui.min_rect().min;
        page_title(
            ui,
            scale,
            14.0,
            &self.labels.folio,
            Color32::from_rgb(96, 0, 96),
        );
        let harry_page = self.folio_page == 6;
        let selected = if harry_page {
            self.player.wizard_cards[24]
        } else {
            self.selected_card
        };
        let big = selected
            .and_then(|id| self.textures.folio_cards.get(&id))
            .map_or(&self.textures.folio_missing_big, |card| &card.big);
        draw_texture(ui.painter(), origin, scale, big, Pos2::new(182.0, 31.0));

        if !harry_page {
            for (index, (x, y)) in [(49.0, 130.0), (49.0, 268.0), (449.0, 131.0), (451.0, 268.0)]
                .into_iter()
                .enumerate()
            {
                let card = self.player.wizard_cards[self.folio_page * 4 + index];
                let texture = card
                    .and_then(|id| self.textures.folio_cards.get(&id))
                    .map_or(&self.textures.folio_missing_small, |card| &card.small);
                if textured_button(ui, scale, x, y, texture, texture, "") {
                    self.selected_card = card;
                }
            }
        }

        let description = selected
            .and_then(|id| self.card_descriptions.get(&id))
            .cloned()
            .unwrap_or_else(|| {
                harry_page
                    .then(|| self.harry_card_objective.clone())
                    .unwrap_or_default()
            });
        if !description.is_empty() {
            let galley = ui.painter().layout(
                description,
                FontId::proportional(14.0 * scale),
                Color32::from_rgb(96, 0, 96),
                210.0 * scale,
            );
            ui.painter().galley(
                origin + Vec2::new(211.0, 315.0) * scale,
                galley,
                Color32::from_rgb(96, 0, 96),
            );
        }

        if self.folio_page > 0
            && textured_button(
                ui,
                scale,
                80.0,
                400.0,
                &self.textures.quidditch_back,
                &self.textures.quidditch_back_hover,
                "",
            )
        {
            self.folio_page -= 1;
        }
        if self.folio_page < 6
            && textured_button(
                ui,
                scale,
                485.0,
                400.0,
                &self.textures.folio_right,
                &self.textures.folio_right_hover,
                "",
            )
        {
            self.folio_page += 1;
        }
        ui.painter().text(
            origin + Vec2::new(305.0, 440.0) * scale,
            Align2::CENTER_CENTER,
            format!("{} / 7", self.folio_page + 1),
            FontId::proportional(14.0 * scale),
            Color32::from_rgb(215, 0, 215),
        );
        if textured_button(
            ui,
            scale,
            565.0,
            431.0,
            &self.textures.back,
            &self.textures.back_hover,
            "",
        ) {
            self.page = Page::Report;
        }
    }

    fn exit_confirmation(&mut self, ui: &mut egui::Ui, scale: f32) {
        confirmation_panel(ui, scale, &self.labels.confirm_exit);
        if menu_button(ui, scale, 205.0, 245.0, &self.labels.yes) {
            self.action = Some(Action::Exit);
        }
        if menu_button(ui, scale, 335.0, 245.0, &self.labels.no) {
            self.confirm_exit = false;
        }
    }

    fn replace_confirmation(&mut self, ui: &mut egui::Ui, scale: f32) {
        confirmation_panel(ui, scale, &self.labels.confirm_replace);
        if menu_button(ui, scale, 205.0, 245.0, &self.labels.yes) {
            if let Some(slot) = self.selected_slot {
                self.start_new_game_story(slot as u32);
            }
            self.confirm_replace = false;
        }
        if menu_button(ui, scale, 335.0, 245.0, &self.labels.no) {
            self.confirm_replace = false;
        }
    }

    fn quit_game_confirmation(&mut self, ui: &mut egui::Ui, scale: f32) {
        confirmation_panel(ui, scale, &self.labels.confirm_quit_game);
        if menu_button(ui, scale, 205.0, 245.0, &self.labels.yes) {
            self.action = Some(Action::LoadLevel("startup.unr".to_owned()));
            self.confirm_quit_game = false;
        }
        if menu_button(ui, scale, 335.0, 245.0, &self.labels.no) {
            self.confirm_quit_game = false;
        }
    }
}

fn confirmation_panel(ui: &egui::Ui, scale: f32, text: &str) {
    let origin = ui.min_rect().min;
    let rect = scaled_rect(origin, scale, 140.0, 170.0, 360.0, 130.0);
    ui.painter()
        .rect_filled(rect, 6.0 * scale, Color32::from_black_alpha(225));
    ui.painter().text(
        origin + Vec2::new(320.0, 205.0) * scale,
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(18.0 * scale),
        Color32::WHITE,
    );
}

fn load_texture(
    context: &egui::Context,
    packages: &mut PackageStore,
    name: &str,
    masked: bool,
) -> Result<UiTexture> {
    let loaded = load_color_image(packages, name, masked)?;
    Ok(UiTexture {
        handle: context.load_texture(name, loaded.image, egui::TextureOptions::NEAREST),
        logical_size: Vec2::new(loaded.logical_size[0] as f32, loaded.logical_size[1] as f32),
    })
}

fn load_optional_texture(
    context: &egui::Context,
    packages: &mut PackageStore,
    name: &str,
    masked: bool,
) -> Result<Option<UiTexture>> {
    if packages.find_localized_object(name, "Texture")?.is_none() {
        return Ok(None);
    }
    load_texture(context, packages, name, masked).map(Some)
}

fn load_color_image(
    packages: &mut PackageStore,
    name: &str,
    masked: bool,
) -> Result<LoadedColorImage> {
    let object = packages
        .find_localized_object(name, "Texture")?
        .with_context(|| format!("shipped UI texture {name} is missing"))?;
    let texture = Texture::decode(&object.package, object.export_index)?;
    let mip = texture
        .mips
        .first()
        .context("shipped UI texture has no mip")?;
    let logical_size = [mip.width as usize, mip.height as usize];
    if let Some(image) =
        openhp1_scene::load_texture_override(packages, &object, [mip.width, mip.height])
    {
        return Ok(LoadedColorImage {
            image: egui::ColorImage::from_rgba_unmultiplied(
                [image.width as usize, image.height as usize],
                &image.rgba,
            ),
            logical_size,
        });
    }
    let package = object.package;
    let ObjectReference::Export(palette_index) = texture.palette else {
        bail!("shipped UI texture {name} has a non-local palette");
    };
    let palette = Palette::decode(&package, palette_index)?;
    let rgba = texture.rgba(0, &palette, masked)?;
    Ok(LoadedColorImage {
        image: egui::ColorImage::from_rgba_unmultiplied(logical_size, &rgba),
        logical_size,
    })
}

fn load_story_pages(
    context: &egui::Context,
    packages: &mut PackageStore,
    pages: &[(&str, &str)],
) -> Result<Vec<StoryPage>> {
    let mut art = HashMap::new();
    for &(graphic, _) in pages {
        if art.contains_key(graphic) {
            continue;
        }
        let pieces: [Option<UiTexture>; 4] = [1, 2, 3, 4]
            .map(|piece| {
                load_optional_texture(
                    context,
                    packages,
                    &format!("StoryBookTest.Default.{graphic}00{piece}"),
                    true,
                )
            })
            .into_iter()
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| anyhow::anyhow!("story art needs four pieces"))?;
        art.insert(graphic, pieces);
    }
    pages
        .iter()
        .map(|(graphic, dialog)| {
            let (sound, text, duration) = if dialog.is_empty() {
                (None, String::new(), Duration::from_secs(3))
            } else {
                let sound = load_audio_clip(packages, &format!("AllDialog.{dialog}"))?;
                let text = packages.localize("HPDialog", "all", dialog);
                if text.is_empty() {
                    bail!("HPDialog.int is missing [all] {dialog}");
                }
                let duration = sound.duration()?;
                (Some(sound), text, duration)
            };
            Ok(StoryPage {
                art: art
                    .get(graphic)
                    .context("story art was not loaded")?
                    .clone(),
                text,
                sound,
                duration,
            })
        })
        .collect()
}

fn load_options_background(
    context: &egui::Context,
    packages: &mut PackageStore,
) -> Result<Vec<UiTexture>> {
    let mut images = (1..=6)
        .map(|index| {
            load_color_image(
                packages,
                &format!("HPMenu.Icons.FEOptionsBackTexture{index}"),
                false,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let mut clean = (1..=6)
        .map(|index| {
            load_color_image(
                packages,
                &format!("HPMenu.Icons.HPLevelInfoBackground{index}"),
                false,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    if images
        .iter()
        .chain(&clean)
        .any(|loaded| loaded.logical_size != [256, 256])
    {
        bail!("shipped parchment background tiles must be 256x256");
    }
    let tile_size = normalize_options_tiles(&mut images, &mut clean)?;
    let mut images = images
        .into_iter()
        .map(|loaded| loaded.image)
        .collect::<Vec<_>>();
    let clean = clean
        .into_iter()
        .map(|loaded| loaded.image)
        .collect::<Vec<_>>();
    restore_options_span(&mut images, &clean, 65..115, tile_size);
    restore_options_span(&mut images, &clean, 193..275, tile_size);
    Ok(images
        .into_iter()
        .enumerate()
        .map(|(index, image)| UiTexture {
            handle: context.load_texture(
                format!("OpenHP1 options background {}", index + 1),
                image,
                egui::TextureOptions::NEAREST,
            ),
            logical_size: Vec2::splat(256.0),
        })
        .collect())
}

fn normalize_options_tiles(
    images: &mut [LoadedColorImage],
    clean: &mut [LoadedColorImage],
) -> Result<usize> {
    let scale = images
        .iter()
        .chain(clean.iter())
        .map(|loaded| {
            loaded.image.size[0]
                .div_ceil(256)
                .max(loaded.image.size[1].div_ceil(256))
        })
        .max()
        .unwrap_or(1)
        .max(1);
    let tile_size = 256usize
        .checked_mul(scale)
        .context("parchment texture scale is too large")?;
    for loaded in images.iter_mut().chain(clean.iter_mut()) {
        if loaded.image.size != [tile_size, tile_size] {
            loaded.image = resize_color_image(&loaded.image, tile_size)?;
        }
    }
    Ok(tile_size)
}

fn resize_color_image(image: &egui::ColorImage, size: usize) -> Result<egui::ColorImage> {
    let [source_width, source_height] = image.size;
    if source_width == 0 || source_height == 0 {
        bail!("parchment texture has zero dimensions");
    }
    let mut pixels = Vec::with_capacity(
        size.checked_mul(size)
            .context("parchment texture size is too large")?,
    );
    for y in 0..size {
        let source_y = y * source_height / size;
        for x in 0..size {
            pixels.push(image.pixels[source_y * source_width + x * source_width / size]);
        }
    }
    Ok(egui::ColorImage::new([size, size], pixels))
}

fn restore_options_span(
    images: &mut [egui::ColorImage],
    clean: &[egui::ColorImage],
    rows: std::ops::Range<usize>,
    tile_size: usize,
) {
    const LEFT: usize = 132;
    const RIGHT: usize = 320;
    const FEATHER: usize = 8;
    let scale = tile_size / 256;
    let left = LEFT * scale;
    let right = RIGHT * scale;
    let feather = FEATHER * scale;
    let top = rows.start * scale;
    let bottom = rows.end * scale;
    for y in top..bottom {
        for x in left..right {
            let distance = (x - left)
                .min(right - 1 - x)
                .min(y - top)
                .min(bottom - 1 - y)
                .min(feather);
            let original = tiled_pixel(images, x, y, tile_size);
            let replacement = tiled_pixel(clean, x, y, tile_size);
            *tiled_pixel_mut(images, x, y, tile_size) =
                interpolate_color(original, replacement, distance, feather);
        }
    }
}

fn tiled_pixel(images: &[egui::ColorImage], x: usize, y: usize, tile_size: usize) -> Color32 {
    let tile = y / tile_size * 3 + x / tile_size;
    images[tile].pixels[y % tile_size * tile_size + x % tile_size]
}

fn tiled_pixel_mut(
    images: &mut [egui::ColorImage],
    x: usize,
    y: usize,
    tile_size: usize,
) -> &mut Color32 {
    let tile = y / tile_size * 3 + x / tile_size;
    &mut images[tile].pixels[y % tile_size * tile_size + x % tile_size]
}

fn interpolate_color(left: Color32, right: Color32, amount: usize, total: usize) -> Color32 {
    let left = left.to_array();
    let right = right.to_array();
    let channel = |index| {
        ((usize::from(left[index]) * (total - amount) + usize::from(right[index]) * amount) / total)
            as u8
    };
    Color32::from_rgba_unmultiplied(channel(0), channel(1), channel(2), channel(3))
}

fn load_save_thumbnail(
    context: &egui::Context,
    game_root: &Path,
    save_dir: &Path,
    slot: usize,
) -> Option<UiTexture> {
    let save = fs::read(save_dir.join(format!("save{slot}.usa"))).ok()?;
    let level = ScriptRuntime::saved_game_map(&save)
        .ok()
        .and_then(|map| map_stem(&map));
    let directory = fs::read_dir(game_root.join("Save")).ok()?;
    let files = directory
        .filter_map(Result::ok)
        .filter_map(|entry| {
            Some((
                entry.file_name().to_str()?.to_ascii_lowercase(),
                entry.path(),
            ))
        })
        .collect::<HashMap<_, _>>();
    let path = level
        .and_then(|level| files.get(&format!("sgs {level}.bmp")).cloned())
        .or_else(|| files.get("defaultgamesnap.bmp").cloned())?;
    let image = decode_indexed_bmp(&fs::read(path).ok()?).ok()?;
    let logical_size = Vec2::new(image.size[0] as f32, image.size[1] as f32);
    Some(UiTexture {
        handle: context.load_texture(
            format!("save-thumbnail-{slot}"),
            image,
            egui::TextureOptions::NEAREST,
        ),
        logical_size,
    })
}

fn map_stem(map: &str) -> Option<String> {
    let filename = map.rsplit(['/', '\\']).next()?;
    Some(
        filename
            .strip_suffix(".unr")
            .unwrap_or(filename)
            .to_ascii_lowercase(),
    )
}

fn decode_indexed_bmp(bytes: &[u8]) -> Result<egui::ColorImage> {
    let u16_at = |offset| {
        bytes
            .get(offset..offset + 2)
            .map(|value| u16::from_le_bytes([value[0], value[1]]))
    };
    let u32_at = |offset| {
        bytes
            .get(offset..offset + 4)
            .map(|value| u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
    };
    if bytes.get(..2) != Some(b"BM")
        || u16_at(26) != Some(1)
        || u16_at(28) != Some(8)
        || u32_at(30) != Some(0)
    {
        bail!("save thumbnail is not an uncompressed 8-bit BMP");
    }
    let data_offset = usize::try_from(u32_at(10).context("BMP has no pixel offset")?)?;
    let dib_size = usize::try_from(u32_at(14).context("BMP has no DIB header")?)?;
    let width = i32::from_le_bytes(bytes.get(18..22).context("BMP has no width")?.try_into()?);
    let signed_height =
        i32::from_le_bytes(bytes.get(22..26).context("BMP has no height")?.try_into()?);
    if width <= 0 || signed_height == 0 {
        bail!("save thumbnail has invalid dimensions");
    }
    let width = usize::try_from(width)?;
    let height = usize::try_from(signed_height.unsigned_abs())?;
    let colors = match usize::try_from(u32_at(46).unwrap_or(0))? {
        0 => 256,
        colors => colors,
    };
    let palette_offset = 14usize
        .checked_add(dib_size)
        .context("BMP palette overflow")?;
    let palette_end = palette_offset
        .checked_add(colors.checked_mul(4).context("BMP palette overflow")?)
        .context("BMP palette overflow")?;
    if palette_end > data_offset || palette_end > bytes.len() {
        bail!("save thumbnail palette is truncated");
    }
    let stride = width.checked_add(3).context("BMP row overflow")? & !3;
    let pixel_end = data_offset
        .checked_add(stride.checked_mul(height).context("BMP pixel overflow")?)
        .context("BMP pixel overflow")?;
    if pixel_end > bytes.len() {
        bail!("save thumbnail pixels are truncated");
    }
    let rgba_len = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .context("BMP image size overflow")?;
    let mut rgba = vec![0; rgba_len];
    for y in 0..height {
        let source_y = if signed_height > 0 { height - 1 - y } else { y };
        for x in 0..width {
            let index = usize::from(bytes[data_offset + source_y * stride + x]);
            if index >= colors {
                bail!("save thumbnail uses a missing palette color");
            }
            let palette = palette_offset + index * 4;
            let pixel = (y * width + x) * 4;
            rgba[pixel..pixel + 4].copy_from_slice(&[
                bytes[palette + 2],
                bytes[palette + 1],
                bytes[palette],
                255,
            ]);
        }
    }
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [width, height],
        &rgba,
    ))
}

fn load_audio_clip(packages: &mut PackageStore, name: &str) -> Result<AudioClip> {
    let ResolvedObject {
        package,
        export_index,
    } = packages
        .find_localized_object(name, "Sound")?
        .with_context(|| format!("shipped story sound {name} is missing"))?;
    Ok(AudioClip::decode(&package, export_index)?)
}

fn story_timing(now: Instant, narration: Duration) -> (Option<Instant>, Option<Instant>) {
    (
        Some(now + STORY_MIN_TIME_ON_PAGE - STORY_SOUND_ADVANCE),
        Some(now + STORY_MIN_TIME_ON_PAGE + narration + STORY_TRAILING_TIME),
    )
}

fn end_game_story_advance(page: usize, beans: i32, cards: u8) -> (usize, bool) {
    if page == 2 && (beans < 250 || cards < 24) {
        (4, false)
    } else {
        (1, page == 2)
    }
}

fn draw_credits(ui: &egui::Ui, scale: f32) {
    let font = FontId::proportional(14.0 * scale);
    let line_height = ui
        .painter()
        .layout_no_wrap("Final Results".to_owned(), font.clone(), Color32::WHITE)
        .size()
        .y;
    let lines_per_page = (350.0 * scale / line_height) as usize;
    for (index, line) in CREDITS_LINES.iter().take(lines_per_page).enumerate() {
        ui.painter().text(
            ui.min_rect().min + Vec2::new(320.0 * scale, 50.0 * scale + index as f32 * line_height),
            Align2::CENTER_TOP,
            *line,
            font.clone(),
            Color32::WHITE,
        );
    }
}

fn draw_texture(
    painter: &egui::Painter,
    origin: Pos2,
    scale: f32,
    texture: &UiTexture,
    position: Pos2,
) {
    let size = texture.size_vec2() * scale;
    let position = origin + position.to_vec2() * scale;
    painter.image(
        texture.id(),
        Rect::from_min_size(position, size),
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn draw_countdown(
    painter: &egui::Painter,
    origin: Pos2,
    scale: f32,
    empty: &UiTexture,
    full: &UiTexture,
    remaining: f32,
) {
    let size = full.size_vec2();
    let position = Pos2::new(
        REFERENCE_SIZE.x - 8.0 - size.x,
        REFERENCE_SIZE.y - 8.0 - size.y,
    );
    draw_texture(painter, origin, scale, empty, position);
    let (source_y, height) = countdown_fill(size.y, remaining);
    painter.image(
        full.id(),
        Rect::from_min_size(
            origin + (position.to_vec2() + Vec2::new(0.0, source_y)) * scale,
            Vec2::new(size.x, height) * scale,
        ),
        Rect::from_min_max(
            Pos2::new(0.0, source_y / size.y),
            Pos2::new(1.0, (source_y + height) / size.y),
        ),
        Color32::WHITE,
    );
}

fn draw_boss_health(
    painter: &egui::Painter,
    canvas: Rect,
    textures: &UiTextures,
    boss: &BossHealthUiState,
) {
    match boss {
        BossHealthUiState::Voldemort(health) => draw_boss_bar(
            painter,
            canvas,
            &textures.hud_enemy_empty,
            &textures.hud_enemy_voldemort,
            97.0,
            8.0,
            *health,
        ),
        BossHealthUiState::Peeves(health) => draw_boss_bar(
            painter,
            canvas,
            &textures.hud_enemy_empty,
            &textures.hud_enemy_peeves,
            97.0,
            8.0,
            *health,
        ),
        BossHealthUiState::Malfoy(health) => draw_boss_bar(
            painter,
            canvas,
            &textures.hud_enemy_empty,
            &textures.hud_enemy_malfoy,
            97.0,
            8.0,
            *health,
        ),
        BossHealthUiState::Fluffy(heads) => {
            let width = textures.hud_enemy_fluffy_awake.size_vec2().x;
            for (x, head) in [
                8.0,
                (REFERENCE_SIZE.x - width) / 2.0,
                REFERENCE_SIZE.x - 8.0 - width,
            ]
            .into_iter()
            .zip(heads)
            {
                draw_boss_bar(
                    painter,
                    canvas,
                    &textures.hud_enemy_empty,
                    if head.asleep {
                        &textures.hud_enemy_fluffy_asleep
                    } else {
                        &textures.hud_enemy_fluffy_awake
                    },
                    38.0,
                    x,
                    head.health,
                );
            }
        }
    }
}

fn draw_boss_bar(
    painter: &egui::Painter,
    canvas: Rect,
    empty: &UiTexture,
    full: &UiTexture,
    head_width: f32,
    x: f32,
    health: f32,
) {
    let scale = canvas.width() / REFERENCE_SIZE.x;
    let size = full.size_vec2();
    let position = Pos2::new(x, REFERENCE_SIZE.y - size.y / 2.0 - 36.0);
    draw_texture(painter, canvas.min, scale, empty, position);
    let width = boss_fill_width(size.x, head_width, health);
    painter.image(
        full.id(),
        Rect::from_min_size(
            canvas.min + position.to_vec2() * scale,
            Vec2::new(width, size.y) * scale,
        ),
        Rect::from_min_max(Pos2::ZERO, Pos2::new(width / size.x, 1.0)),
        Color32::WHITE,
    );
}

fn countdown_fill(height: f32, remaining: f32) -> (f32, f32) {
    let remaining = remaining.clamp(0.0, 1.0);
    let interior = (height - 20.0).max(0.0);
    (
        interior * (1.0 - remaining) + 11.0,
        interior * remaining + 9.0,
    )
}

fn boss_fill_width(width: f32, head_width: f32, health: f32) -> f32 {
    let head_width = head_width.min(width);
    head_width + (width - head_width) * health.clamp(0.0, 1.0)
}

fn draw_centered_texture(
    painter: &egui::Painter,
    origin: Pos2,
    scale: f32,
    texture: &UiTexture,
    x: f32,
    y: f32,
) {
    let size = texture.size_vec2();
    draw_texture(
        painter,
        origin,
        scale,
        texture,
        Pos2::new(x - size.x * 0.5, y - size.y * 0.5),
    );
}

fn draw_report_sand(
    painter: &egui::Painter,
    origin: Pos2,
    scale: f32,
    texture: &UiTexture,
    x: f32,
    y: f32,
    fraction: f32,
) {
    let height = 256.0 * fraction;
    if height <= 0.0 {
        return;
    }
    painter.image(
        texture.id(),
        Rect::from_min_size(
            origin + Vec2::new(x, y + 256.0 - height) * scale,
            Vec2::new(256.0, height) * scale,
        ),
        Rect::from_min_max(Pos2::new(0.0, 1.0 - fraction), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

fn page_title(ui: &egui::Ui, scale: f32, y: f32, text: &str, color: Color32) {
    ui.painter().text(
        ui.min_rect().min + Vec2::new(320.0, y) * scale,
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(18.0 * scale),
        color,
    );
}

fn menu_button(ui: &mut egui::Ui, scale: f32, x: f32, y: f32, text: &str) -> bool {
    let rect = scaled_rect(ui.min_rect().min, scale, x, y, 140.0, 25.0);
    let response = ui.interact(
        rect,
        Id::unique((text, x.to_bits(), y.to_bits())),
        Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(16.0 * scale),
        if response.hovered() {
            Color32::RED
        } else {
            Color32::WHITE
        },
    );
    response.clicked()
}

fn option_text(ui: &egui::Ui, scale: f32, x: f32, y: f32, text: &str, color: Color32) {
    ui.painter().text(
        ui.min_rect().min + Vec2::new(x, y) * scale,
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(10.0 * scale),
        color,
    );
}

fn option_label(ui: &egui::Ui, scale: f32, x: f32, y: f32, text: &str, color: Color32) {
    ui.painter().text(
        ui.min_rect().min + Vec2::new(x, y + 8.0) * scale,
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(10.0 * scale),
        color,
    );
}

fn option_button(
    ui: &mut egui::Ui,
    scale: f32,
    x: f32,
    y: f32,
    texture: &UiTexture,
    text: &str,
) -> bool {
    let rect = scaled_rect(ui.min_rect().min, scale, x, y, 134.0, 18.0);
    let response = ui.interact(
        rect,
        Id::unique(("option", x.to_bits(), y.to_bits())),
        Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().image(
            texture.id(),
            rect,
            texture_uv(texture, Vec2::new(134.0, 18.0)),
            Color32::WHITE,
        );
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(10.0 * scale),
        Color32::BLACK,
    );
    response.clicked()
}

fn graphics_button(ui: &mut egui::Ui, scale: f32, x: f32, y: f32, width: f32, text: &str) -> bool {
    let rect = scaled_rect(ui.min_rect().min, scale, x, y, width, 22.0);
    let response = ui.interact(
        rect,
        Id::unique(("graphics option", x.to_bits(), y.to_bits())),
        Sense::click(),
    );
    ui.painter().rect_filled(
        rect,
        4.0 * scale,
        if response.hovered() {
            Color32::from_rgb(131, 102, 154)
        } else {
            Color32::from_rgb(91, 69, 113)
        },
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(11.0 * scale),
        Color32::WHITE,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

fn graphics_combo_list(
    ui: &mut egui::Ui,
    scale: f32,
    x: f32,
    y: f32,
    width: f32,
    items: &[String],
    selected: usize,
) -> Option<usize> {
    let origin = ui.min_rect().min;
    let item_height = 17.0;
    let popup = scaled_rect(
        origin,
        scale,
        x,
        y,
        width,
        6.0 + item_height * items.len() as f32,
    );
    ui.painter()
        .rect_filled(popup, 4.0 * scale, Color32::from_rgb(218, 196, 125));
    let responses = items
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let rect = scaled_rect(
                origin,
                scale,
                x,
                y + 3.0 + item_height * index as f32,
                width,
                item_height,
            );
            ui.interact(
                rect,
                Id::unique(("option combo", x.to_bits(), y.to_bits(), index)),
                Sense::click(),
            )
        })
        .collect::<Vec<_>>();
    let hovered = responses.iter().position(egui::Response::hovered);
    for (index, (item, response)) in items.iter().zip(&responses).enumerate() {
        if hovered == Some(index) || (hovered.is_none() && selected == index) {
            ui.painter()
                .rect_filled(response.rect, 0.0, Color32::from_rgb(139, 118, 70));
        }
        ui.painter().text(
            response.rect.min + Vec2::new(10.0, item_height * 0.5) * scale,
            Align2::LEFT_CENTER,
            item,
            FontId::proportional(10.0 * scale),
            Color32::BLACK,
        );
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked() {
            return Some(index);
        }
    }
    None
}

fn graphics_resolutions(current: [u32; 2]) -> Vec<([u32; 2], String)> {
    let mut resolutions = RESOLUTION_PRESETS
        .iter()
        .map(|(size, label)| (*size, (*label).to_owned()))
        .collect::<Vec<_>>();
    if !resolutions.iter().any(|(size, _)| *size == current) {
        resolutions.push((current, format!("{}x{} (Custom)", current[0], current[1])));
    }
    resolutions
}

fn tone_mapper_label(tone_mapper: ToneMapper) -> &'static str {
    match tone_mapper {
        ToneMapper::AgX => "AgX",
        ToneMapper::Reinhard => "Reinhard",
        ToneMapper::Aces => "ACES",
    }
}

fn ambient_occlusion_label(ambient_occlusion: AmbientOcclusion) -> &'static str {
    match ambient_occlusion {
        AmbientOcclusion::Off => "Off",
        AmbientOcclusion::Ssao => "SSAO",
        AmbientOcclusion::XeGtao => "XeGTAO",
    }
}

fn config_value(packages: &PackageStore, config: &str, section: &str, key: &str) -> Option<String> {
    packages
        .config_values(config, section, key)
        .into_iter()
        .next()
}

fn config_bool(packages: &PackageStore, config: &str, section: &str, key: &str) -> bool {
    config_value(packages, config, section, key)
        .is_some_and(|value| value.eq_ignore_ascii_case("true") || value == "1")
}

fn quidditch_unlock(packages: &PackageStore) -> u8 {
    packages
        .config_values("HP", "HPMenu.FEQuidMatchPage", "unlocked")
        .first()
        .and_then(|value| value.parse::<u8>().ok())
        .unwrap_or_default()
        .min(2)
}

fn save_quidditch_unlock(packages: &PackageStore, level: u8) -> Result<()> {
    packages.save_config(
        "HP",
        &[ConfigEntry {
            section: "HPMenu.FEQuidMatchPage".to_owned(),
            key: "unlocked".to_owned(),
            values: vec![level.to_string()],
        }],
    )?;
    Ok(())
}

fn changed_hud_counters(previous: &PlayerUiState, current: &PlayerUiState) -> [bool; 4] {
    let values = |player: &PlayerUiState| {
        [
            player.fire_seeds,
            player.stars,
            player.house_points_harry,
            player.beans,
        ]
    };
    let previous = values(previous);
    let current = values(current);
    std::array::from_fn(|index| previous[index] != current[index])
}

fn option_slider(
    ui: &mut egui::Ui,
    scale: f32,
    x: f32,
    y: f32,
    track: &UiTexture,
    knob: &UiTexture,
    value: &mut f32,
) -> bool {
    let origin = ui.min_rect().min;
    let rect = scaled_rect(origin, scale, x, y, 134.0, 25.0);
    let response = ui.interact(
        rect,
        Id::unique(("slider", x.to_bits(), y.to_bits())),
        Sense::click_and_drag(),
    );
    let changed = (response.clicked() || response.dragged())
        && response.interact_pointer_pos().is_some_and(|pointer| {
            let next = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            let changed = (*value - next).abs() > f32::EPSILON;
            *value = next;
            changed
        });
    let track_rect = Rect::from_min_size(
        origin + Vec2::new(x, y + 8.0) * scale,
        Vec2::new(134.0, 9.0) * scale,
    );
    if response.hovered() {
        ui.painter().image(
            track.id(),
            track_rect,
            texture_uv(track, Vec2::new(134.0, 9.0)),
            Color32::WHITE,
        );
    }
    let knob_width = 9.0 * scale;
    let knob_position = Pos2::new(
        rect.left() + (rect.width() - knob_width) * *value,
        rect.top(),
    );
    ui.painter().image(
        knob.id(),
        Rect::from_min_size(knob_position, Vec2::new(9.0, 25.0) * scale),
        texture_uv(knob, Vec2::new(9.0, 25.0)),
        Color32::WHITE,
    );
    changed
}

fn graphics_slider(
    ui: &mut egui::Ui,
    scale: f32,
    x: f32,
    y: f32,
    width: f32,
    knob: &UiTexture,
    value: &mut f32,
) -> bool {
    let rect = scaled_rect(ui.min_rect().min, scale, x, y, width, 25.0);
    let response = ui.interact(
        rect,
        Id::unique(("graphics slider", x.to_bits(), y.to_bits())),
        Sense::click_and_drag(),
    );
    let changed = (response.clicked() || response.dragged())
        && response.interact_pointer_pos().is_some_and(|pointer| {
            let next = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            let changed = (*value - next).abs() > f32::EPSILON;
            *value = next;
            changed
        });
    let track = Rect::from_min_size(
        rect.min + Vec2::new(0.0, 8.0) * scale,
        Vec2::new(width, 9.0) * scale,
    );
    ui.painter().rect_filled(
        track,
        4.0 * scale,
        if response.hovered() {
            Color32::from_rgb(131, 102, 154)
        } else {
            Color32::from_rgb(91, 69, 113)
        },
    );
    let knob_width = 9.0 * scale;
    let knob_position = Pos2::new(
        rect.left() + (rect.width() - knob_width) * *value,
        rect.top(),
    );
    ui.painter().image(
        knob.id(),
        Rect::from_min_size(knob_position, Vec2::new(9.0, 25.0) * scale),
        texture_uv(knob, Vec2::new(9.0, 25.0)),
        Color32::WHITE,
    );
    changed
}

fn graphics_slider_reset(
    ui: &mut egui::Ui,
    scale: f32,
    y: f32,
    value: f32,
    color: Color32,
) -> bool {
    option_text(ui, scale, 478.0, y + 12.5, &format!("{value:.2}"), color);
    graphics_button(ui, scale, 505.0, y + 1.5, 30.0, "<-")
}

fn option_checkbox(
    ui: &mut egui::Ui,
    scale: f32,
    x: f32,
    y: f32,
    off: &UiTexture,
    on: &UiTexture,
    text: &str,
    text_color: Color32,
    checked: bool,
) -> bool {
    let texture = if checked { on } else { off };
    let rect = scaled_rect(ui.min_rect().min, scale, x, y, 160.0, 18.0);
    let response = ui.interact(
        rect,
        Id::unique(("check", x.to_bits(), y.to_bits())),
        Sense::click(),
    );
    ui.painter().image(
        texture.id(),
        Rect::from_min_size(rect.min, Vec2::new(12.0, 12.0) * scale),
        texture_uv(texture, Vec2::new(12.0, 12.0)),
        Color32::WHITE,
    );
    ui.painter().text(
        rect.min + Vec2::new(17.0, 8.0) * scale,
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(10.0 * scale),
        text_color,
    );
    response.clicked()
}

fn texture_uv(texture: &UiTexture, size: Vec2) -> Rect {
    let texture_size = texture.size_vec2();
    Rect::from_min_max(
        Pos2::ZERO,
        Pos2::new(
            size.x.min(texture_size.x) / texture_size.x,
            size.y.min(texture_size.y) / texture_size.y,
        ),
    )
}

fn hud_counter_text_offset(texture_size: Vec2, value: i32) -> Vec2 {
    Vec2::new(
        texture_size.x * 0.5 - if value < 10 { 5.0 } else { 10.0 },
        texture_size.y * 0.5 + 5.0,
    )
}

fn textured_button(
    ui: &mut egui::Ui,
    scale: f32,
    x: f32,
    y: f32,
    texture: &UiTexture,
    hover_texture: &UiTexture,
    text: &str,
) -> bool {
    let rect = scaled_rect(
        ui.min_rect().min,
        scale,
        x,
        y,
        texture.size_vec2().x,
        texture.size_vec2().y,
    );
    let response = ui.interact(
        rect,
        Id::unique(("texture button", x.to_bits(), y.to_bits())),
        Sense::click(),
    );
    let texture = if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        hover_texture
    } else {
        texture
    };
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
    if !text.is_empty() {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(16.0 * scale),
            if response.hovered() {
                Color32::WHITE
            } else {
                Color32::from_rgb(250, 4, 30)
            },
        );
    }
    response.clicked()
}

fn scaled_rect(origin: Pos2, scale: f32, x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::from_min_size(
        origin + Vec2::new(x, y) * scale,
        Vec2::new(width * scale, height * scale),
    )
}

fn is_startup_map(path: &Path) -> bool {
    path.file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("startup"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_only_opens_for_the_authored_startup_map() {
        assert!(is_startup_map(Path::new("game/Maps/STARTUP.unr")));
        assert!(!is_startup_map(Path::new("game/Maps/Entry.unr")));
        assert!(!is_startup_map(Path::new("game/Maps/Lev_Tut1.unr")));
    }

    #[test]
    fn final_story_skips_reward_pages_or_awards_harrys_card() {
        assert_eq!(end_game_story_advance(2, 249, 24), (4, false));
        assert_eq!(end_game_story_advance(2, 250, 23), (4, false));
        assert_eq!(end_game_story_advance(2, 250, 24), (1, true));
        assert_eq!(end_game_story_advance(3, 0, 0), (1, false));
    }

    #[test]
    fn story_catalog_matches_shipped_page_counts() {
        assert_eq!(
            STORY_BOOKS.map(|story| story.len()),
            [2, 1, 1, 14, 8, 6, 13, 0, 0, 1, 0, 0, 0, 8, 1, 1, 1]
        );
        assert_eq!(STORY_BOOKS[16], [("TempCredits0_", "")]);
    }

    #[test]
    #[ignore = "requires local original game files"]
    fn all_story_assets_load_from_shipped_packages() {
        let game_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../res");
        let mut packages =
            PackageStore::scan_game_root(&game_root, &openhp1_package::GameProfile::HP1.settings())
                .unwrap();
        let context = egui::Context::default();
        let loaded = STORY_BOOKS
            .iter()
            .map(|story| load_story_pages(&context, &mut packages, story).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(loaded.iter().map(Vec::len).sum::<usize>(), 57);
        let opening = &loaded[3];
        assert!(opening[0].duration > Duration::from_secs(6));
        assert!(opening[13].duration < Duration::from_secs(6));
        assert!(opening.iter().all(|page| {
            page.sound
                .as_ref()
                .is_some_and(|sound| !sound.data().starts_with(b"RIFF"))
        }));
        assert!(loaded[16][0].art.iter().all(Option::is_none));
        assert!(loaded[16][0].sound.is_none());
    }

    #[test]
    #[ignore = "requires local original game files"]
    fn quidditch_unlock_migrates_from_the_misplaced_save_config() {
        let game_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../res");
        let settings_dir = std::env::temp_dir().join(format!(
            "openhp1-quidditch-unlock-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let save_dir = settings_dir.join("Saves");
        fs::create_dir_all(&save_dir).unwrap();
        let hp1 = GameSettings::new(openhp1_package::GameProfile::HP1, &settings_dir);
        let misplaced = PackageStore::scan_game_root(&game_root, &hp1.with_dir(&save_dir)).unwrap();
        save_quidditch_unlock(&misplaced, 1).unwrap();

        let mut ui = GameUi::load(
            &egui::Context::default(),
            &game_root,
            &game_root.join("Maps/startup.unr"),
            &hp1,
            &save_dir,
            OptionsState {
                graphics: GraphicsSettings::default(),
                gameplay: GameplaySettings::default(),
                music_volume: 1.0,
                sound_volume: 1.0,
            },
        )
        .unwrap();

        assert_eq!(ui.quidditch_unlocked, 1);
        ui.unlock_quidditch(2).unwrap();
        let settings = PackageStore::scan_game_root(&game_root, &hp1).unwrap();
        assert_eq!(quidditch_unlock(&settings), 2);
        assert_eq!(quidditch_unlock(&misplaced), 1);
        fs::remove_dir_all(settings_dir).unwrap();
    }

    #[test]
    fn save_thumbnail_decodes_bottom_up_indexed_bmp() {
        let mut bmp = vec![0; 70];
        bmp[..2].copy_from_slice(b"BM");
        bmp[2..6].copy_from_slice(&70u32.to_le_bytes());
        bmp[10..14].copy_from_slice(&62u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&2i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&2i32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&8u16.to_le_bytes());
        bmp[46..50].copy_from_slice(&2u32.to_le_bytes());
        bmp[58..62].copy_from_slice(&[0, 0, 255, 0]);
        bmp[62..66].copy_from_slice(&[1, 0, 0, 0]);
        bmp[66..70].copy_from_slice(&[0, 1, 0, 0]);

        let image = decode_indexed_bmp(&bmp).unwrap();
        assert_eq!(image.size, [2, 2]);
        assert_eq!(image.pixels[0], Color32::BLACK);
        assert_eq!(image.pixels[1], Color32::RED);
        assert_eq!(image.pixels[2], Color32::RED);
        assert_eq!(map_stem(r"Maps\Lev_Tut1.unr").as_deref(), Some("lev_tut1"));
    }

    #[test]
    fn options_background_cleanup_accepts_upscaled_tiles() {
        assert_eq!(
            interpolate_color(Color32::BLACK, Color32::WHITE, 1, 2),
            Color32::from_rgb(127, 127, 127)
        );
        let mut images = [LoadedColorImage {
            image: egui::ColorImage::filled([256, 256], Color32::BLACK),
            logical_size: [256, 256],
        }];
        let mut clean = [LoadedColorImage {
            image: egui::ColorImage::filled([512, 512], Color32::WHITE),
            logical_size: [256, 256],
        }];

        assert_eq!(
            normalize_options_tiles(&mut images, &mut clean).unwrap(),
            512
        );
        assert_eq!(images[0].image.size, [512, 512]);
        assert_eq!(clean[0].image.size, [512, 512]);
    }

    #[test]
    fn folio_table_has_one_texture_pair_for_each_authored_card() {
        assert_eq!(WIZARD_CARDS.len(), 25);
        assert_eq!(
            WIZARD_CARDS
                .iter()
                .map(|(id, _, _)| id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            25
        );
    }

    #[test]
    fn hud_only_reveals_the_counter_whose_authored_value_changed() {
        let previous = PlayerUiState {
            beans: 4,
            stars: 2,
            fire_seeds: 1,
            house_points_harry: 10,
            ..PlayerUiState::default()
        };
        let current = PlayerUiState {
            beans: 5,
            ..previous.clone()
        };
        assert_eq!(
            changed_hud_counters(&previous, &current),
            [false, false, false, true]
        );
    }

    #[test]
    fn hud_counter_numbers_use_the_authored_base_item_offsets() {
        assert_eq!(
            hud_counter_text_offset(Vec2::new(64.0, 64.0), 9),
            Vec2::new(27.0, 37.0)
        );
        assert_eq!(
            hud_counter_text_offset(Vec2::new(64.0, 64.0), 10),
            Vec2::new(22.0, 37.0)
        );
    }

    #[test]
    fn authored_timer_and_boss_bars_preserve_their_end_caps() {
        assert_eq!(countdown_fill(100.0, 0.0), (91.0, 9.0));
        assert_eq!(countdown_fill(100.0, 0.5), (51.0, 49.0));
        assert_eq!(countdown_fill(100.0, 1.0), (11.0, 89.0));
        assert_eq!(boss_fill_width(200.0, 97.0, 0.0), 97.0);
        assert_eq!(boss_fill_width(200.0, 97.0, 0.5), 148.5);
        assert_eq!(boss_fill_width(200.0, 97.0, 1.0), 200.0);
    }

    #[test]
    fn quidditch_league_uses_the_compiled_six_match_schedule_and_final() {
        assert_eq!(
            QUIDDITCH_FIXTURES.map(|game| (
                game.home,
                game.visitor,
                game.other_home,
                game.other_visitor
            )),
            [
                (0, 3, 1, 2),
                (0, 1, 2, 3),
                (0, 2, 1, 3),
                (3, 0, 2, 1),
                (1, 0, 3, 2),
                (2, 0, 3, 1),
            ]
        );

        let mut league = QuidditchLeague::default();
        league.restart();
        league.random = 1;
        for _ in 0..QUIDDITCH_FIXTURES.len() {
            league.finish(200, 100);
        }
        assert!(league.finals);
        assert_eq!(league.current_game, 6);
        assert_eq!(league.final_teams[0], 0);
        assert!(!league.fixture().level.is_empty());
        league.finish(200, 100);
        assert_eq!(league.screen, QuidditchScreen::FinalResults);
    }

    #[test]
    fn new_game_story_uses_all_compiled_pages_and_authored_timing() {
        assert_eq!(STORY_BOOKS[3].len(), 14);
        assert_eq!(STORY_BOOKS[3][0], ("3_1_", "StoryBook1"));
        assert_eq!(STORY_BOOKS[3][13], ("3_7_", "StoryBook49"));

        let now = Instant::now();
        let (sound_at, deadline) = story_timing(now, Duration::from_secs(2));
        assert_eq!(
            sound_at.unwrap().duration_since(now),
            Duration::from_millis(1900)
        );
        assert_eq!(
            deadline.unwrap().duration_since(now),
            Duration::from_secs(5)
        );
    }
}
