//! Окно «Аптечки» в стиле Windows XP: раскладка, рисование и обработка мыши.
//! Всё рисуется своими руками (gfx.rs) прямо в буфер окна. Перерисовываются только
//! «грязные» прямоугольники: наведение, нажатие, новые данные, прокрутка.
//! Картинка кота (art) — отдельная область: её рисует движок (main.rs) по своим правилам.

use crate::diag::{Check, Session, SpeedPhase, SpeedProgress};
use crate::fixes;
use crate::gfx::*;
use crate::spravka;
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;

use crate::catalog::{self, CATS};
/// Вкладки: категории показателей (catalog::CATS) и последняя — «Показатели» (что проверять, а что нет).
const N_TABS: usize = CATS.len() + 1;
const SETTINGS_TAB: u8 = CATS.len() as u8;
fn tab_name(i: usize) -> &'static str {
    CATS.get(i).map(|c| c.name()).unwrap_or("Показатели")
}
fn tab_icon(i: usize) -> &'static str {
    CATS.get(i).map(|c| c.icon()).unwrap_or("settings")
}
/// Кнопки панели инструментов: проверить, вкладки по порядку, журнал, лечение.
#[cfg(target_os = "linux")]
const TOOL_ICONS: [&str; N_TABS + 3] = ["check", "net", "ai", "gpu", "dev", "theme", "sys", "settings", "log", "heal"];
#[cfg(not(target_os = "linux"))]
const TOOL_ICONS: [&str; N_TABS + 3] = ["check", "net", "ai", "dev", "theme", "sys", "settings", "log", "heal"];
const TOOL_LOG: u8 = N_TABS as u8 + 1;
const TOOL_HEAL: u8 = N_TABS as u8 + 2;
const LOG_MAX: usize = 400;

/// Журнал окна в файле (папка настроек, только для владельца): переживает перезапуск окна, а при запуске
/// последние строки возвращаются в окно. Не больше 512 КБ: при переполнении остаётся вторая половина.
fn journal_path() -> std::path::PathBuf {
    crate::store::private_dir().join("журнал.txt")
}

fn journal_append(line: &str) {
    use std::io::Write;
    if cfg!(test) || std::env::var_os("UI_SHOT").is_some() {
        return;
    }
    let p = journal_path();
    let date = {
        let t = localtime(now_secs());
        format!("{:04}-{:02}-{:02} ", t.year, t.mon, t.mday)
    };
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 512 * 1024) {
        if let Ok(old) = crate::store::read_text_lossy(&p) {
            let keep = &old[old.len() / 2..];
            let keep = keep.find('\n').map_or(keep, |i| &keep[i + 1..]);
            let _ = crate::store::write_private(&p, keep.as_bytes());
        }
    }
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    if let Ok(mut f) = o.open(&p) {
        let _ = writeln!(f, "{date}{line}");
    }
}

/// Последние n строк журнала из файла (без даты — как в окне), для показа при запуске.
fn journal_tail(n: usize) -> Vec<String> {
    let Ok(t) = crate::store::read_text_lossy(journal_path()) else { return Vec::new() };
    let lines: Vec<&str> = t.lines().collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.get(11..).unwrap_or(l).to_string()).collect()
}
const COL_OK: u32 = 0x007A00;
const COL_WARN: u32 = 0xB36B00;
const COL_BAD: u32 = 0xD40000;
const COL_INFO: u32 = 0x00309C;

fn status_color(st: &str) -> u32 {
    match st {
        "ok" => COL_OK,
        "warn" => COL_WARN,
        "bad" => COL_BAD,
        "info" => COL_INFO,
        _ => BLACK,
    }
}

// ───────────────────────────── Время ─────────────────────────────

pub struct Tm {
    pub mday: i32,
    pub mon: i32,
    pub hour: i32,
    pub min: i32,
    pub sec: i32,
    pub year: i64,
}

#[cfg(unix)]
pub fn localtime(secs: i64) -> Tm {
    #[repr(C)]
    struct C {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        _r: [i32; 3],
        _off: i64,
        _zone: *const u8,
    }
    extern "C" {
        fn localtime_r(t: *const i64, tm: *mut C) -> *mut C;
    }
    let mut c = C { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, _r: [0; 3], _off: 0, _zone: std::ptr::null() };
    unsafe { localtime_r(&secs, &mut c) };
    Tm { mday: c.mday, mon: c.mon + 1, hour: c.hour, min: c.min, sec: c.sec, year: c.year as i64 + 1900 }
}

#[cfg(windows)]
pub fn localtime(secs: i64) -> Tm {
    // struct tm в Windows — 9 int без смещения и зоны
    #[repr(C)]
    struct C {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        _r: [i32; 3],
    }
    extern "C" {
        fn _localtime64_s(tm: *mut C, t: *const i64) -> i32;
    }
    let mut c = C { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, _r: [0; 3] };
    unsafe { _localtime64_s(&mut c, &secs) };
    Tm { mday: c.mday, mon: c.mon + 1, hour: c.hour, min: c.min, sec: c.sec, year: c.year as i64 + 1900 }
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ───────────────────────────── Типы ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    TitleDrag,
    TitleBtn(u8),
    Menu(u8),
    MenuItem(u8, u8),
    Tool(u8),
    Tab(u8),
    /// ячейка строки состояния: 0 — система, 1 — сетевой интерфейс, 2 — часы, 3 — время последней проверки
    Status(u8),
    Check,
    Speed,
    CopyResume,
    SessionsBtn,
    SessionCopy(u8),
    SessionOpen(u8),
    /// «⋯» у реплики кота: список нынешних проблем
    BalloonMore,
    /// пункт этого списка: перейти к проблеме (номер в `St::problems`)
    Problem(u8),
    /// окно выбора цвета: кольцо, квадрат, готовый цвет, кнопки
    PickRing,
    PickSquare,
    PickPreset(u8),
    PickOk,
    PickCancel,
    Fix(u16),
    /// пункт списка действий строки: (строка, номер действия в её `fixes`)
    FixItem(u16, u16),
    /// «Игнорировать» / «Не игнорировать» у строки
    Ignore(u16),
    /// «Игнорировать всё» (все красные и жёлтые) / «Вернуть всё»
    IgnoreAll,
    Row(u16),
    Art,
    /// граница между таблицей и журналом (тянется мышью)
    Split,
    Block,
    Dismiss,
    DlgYes,
    DlgCopy,
    DlgNo,
    SpravkaSave,
    SpravkaClose,
    SpravkaX,
    ScrollUp(u8),
    ScrollDown(u8),
    Thumb(u8),
    Track(u8),
}

/// Элемент для дерева специальных возможностей (main.rs → AccessKit).
pub struct A11yNode {
    pub id: u64,
    pub role: A11yRole,
    pub name: String,
    pub rect: Rect,
    pub selected: bool,
    pub value: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum A11yRole {
    Button,
    MenuItem,
    Tab,
    Row,
    Label,
}

/// Постоянный id элемента по его виду и номеру (FNV-1a от текстового вида Hit); 0 и 1 заняты окном и облачком.
fn a11y_id(h: Hit) -> u64 {
    let mut x: u64 = 0xcbf29ce484222325;
    for b in format!("{h:?}").bytes() {
        x ^= b as u64;
        x = x.wrapping_mul(0x100000001b3);
    }
    x | 2
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Popup {
    None,
    Menu(u8),
    Heal,
    Sessions,
    /// список проблем от кнопки «⋯» у реплики кота
    Problems,
    /// выбор действия у строки с несколькими действиями (первое — заголовок «menu»): номер строки
    RowFixes(u16),
    /// первый список и рядом второй: действия после раскрывающегося пункта «more» (строка, номер этого пункта в
    /// её действиях) до следующего «more»; второй список — в столько колонок, сколько нужно, чтобы влезть в окно
    RowMore(u16, u16),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum MenuAct {
    TextMode,
    Quit,
    CheckAll,
    Speed,
    ToggleLog,
    Fix(u8),
    Spravka,
    /// «Медкарта расхода ИИ»: лимиты и токены по дням и моделям
    Analytics,
    /// значок с лимитами ИИ в верхней панели: включить или выключить
    Tray,
    /// за какими агентами следить — один выбор (tray::agents_choice: 0 — за всеми, 1.. — за одним)
    TrayAgents(u8),
    /// что показывать числом у значка (tray::number_choice: 0 — самый заполненный, 1 — у каждого своё)
    TrayNum(u8),
    /// какой лимит в числе у значка (tray::window_choice: 0 — самый заполненный, 1 — 5 часов, 2 — неделя)
    TrayWin(u8),
    /// черта между разделами меню (не нажимается)
    Sep,
    /// уведомления о лимитах
    LimitsNotify,
    /// картинка (кот за столом) в плашке лимитов; её анимация; точки сессий у значка
    TrayPic,
    TrayAnim,
    TrayDots,
    TrayBlack,
    /// лицензии и уведомления (licenses.rs): положить в папку сеанса и открыть
    Licenses,
    /// анимация картинки в окне / виджета: включить или выключить
    AppAnim,
    WidgetAnim,
    /// инструкция «Свои проверки и исправления» (папка custom/)
    CustomGuide,
    About,
    WidgetShow,
    WidgetStyle(u8),
    WidgetSize(u8),
    /// как часто проверять: 0 редко, 1 обычно, 2 часто (sched.rs, ui.json check_freq)
    Freq(u8),
    /// язык интерфейса: 0 как в системе, 1 русский, 2 английский (i18n.rs, ui.json lang)
    Lang(u8),
}

fn lang_now() -> u8 {
    // APTECHKA_LANG важнее меню — галочка там, где язык на самом деле
    let forced = std::env::var("APTECHKA_LANG").ok();
    match forced.as_deref() {
        Some("ru") => return 1,
        Some("en") => return 2,
        _ => {}
    }
    match crate::i18n::chosen() {
        None => 0,
        Some(crate::i18n::Lang::Ru) => 1,
        Some(crate::i18n::Lang::En) => 2,
    }
}

const FREQ_IDS: [&str; 3] = ["rare", "normal", "often"];

/// Что даёт выключение анимации — по замеру (виртуальная машина, окно 30 с без фокуса, виджет «Окно» средний):
/// окно 0,73% → 0,16% одного ядра, виджет 0,26% → 0,10%.
const ANIM_OFF_APP: &str = "Картинка замерла. Окно тратит в 4–5 раз меньше процессора (в замере 0,7% → 0,2% одного ядра).";
const ANIM_ON_APP: &str = "Кот снова живой.";
const ANIM_OFF_WIDGET: &str =
    "Виджет замер. Выигрыш небольшой: примерно 0,3% → 0,1% одного ядра, а на Linux и Windows закрытый окнами виджет и так спит.";
const ANIM_ON_WIDGET: &str = "Виджет снова живой.";

fn freq_now() -> u8 {
    let v = crate::prefs::load().get("check_freq").and_then(|v| v.as_str()).map(String::from).unwrap_or_default();
    FREQ_IDS.iter().position(|f| *f == v).unwrap_or(1) as u8
}

/// Номер меню «Лечение» в строке меню (его пункты повторяет кнопка с аптечкой).
fn heal_menu() -> u8 {
    menus().iter().position(|(n, _)| *n == "Лечение").unwrap_or(0) as u8
}

fn menus() -> Vec<(&'static str, Vec<(String, MenuAct)>)> {
    let fixes_menu: Vec<(String, MenuAct)> = fixes::GENERAL.iter().enumerate().map(|(i, (_, l))| (l.to_string(), MenuAct::Fix(i as u8))).collect();
    // вкладок («Сеть» … «Показатели») в меню нет: они и так выбираются на самих вкладках, а в меню читались как
    // «что показывать», а не «куда перейти»
    let mut view: Vec<(String, MenuAct)> = vec![("Журнал".into(), MenuAct::ToggleLog)];
    view.push(("Анимация картинки".into(), MenuAct::AppAnim));
    // названия языков — каждое на своём языке (не переводятся), чтобы найти свой в чужом интерфейсе
    view.push((String::new(), MenuAct::Sep));
    view.push(("Язык: как в системе".into(), MenuAct::Lang(0)));
    view.push(("Русский".into(), MenuAct::Lang(1)));
    view.push(("English".into(), MenuAct::Lang(2)));
    let mut m = vec![
        (
            "Файл",
            vec![("Текстовый режим (таблица в терминале)".into(), MenuAct::TextMode), (String::new(), MenuAct::Sep), ("Выход".into(), MenuAct::Quit)],
        ),
        (
            "Проверки",
            vec![
                ("Проверить всё".into(), MenuAct::CheckAll),
                ("Измерить скорость".into(), MenuAct::Speed),
                (String::new(), MenuAct::Sep),
                ("Проверять редко (экономно)".into(), MenuAct::Freq(0)),
                ("Проверять обычно".into(), MenuAct::Freq(1)),
                ("Проверять часто".into(), MenuAct::Freq(2)),
            ],
        ),
        ("Вид", view),
        ("Виджет", widget_menu()),
        ("Лимиты ИИ", limits_menu()),
        ("Лечение", fixes_menu),
        (
            "Справка",
            vec![
                ("Справка от Мяудоктора".into(), MenuAct::Spravka),
                ("Свои проверки и исправления".into(), MenuAct::CustomGuide),
                (String::new(), MenuAct::Sep),
                ("Лицензии".into(), MenuAct::Licenses),
                ("О программе".into(), MenuAct::About),
            ],
        ),
    ];
    // НЕ ВОЗВРАЩАТЬ меню «Виджет» на macOS (даже ради одинаковых меню на всех системах): там виджет —
    // системный (WidgetKit), его добавляют сами через «Изменить виджеты», вид у него один — «Окно»
    // (система не даёт виджетам другую форму), а окно-виджет на рабочем столе на Маке — костыль
    if cfg!(target_os = "macos") {
        m.retain(|(n, _)| *n != "Виджет");
    }
    m
}

/// Меню «Виджет»: показать на рабочем столе · стиль (как в macos/widget и widget_look.rs) · размер ·
/// анимация. Стиль, а не «Вид»: «Вид» — соседнее меню окна, одно слово в двух местах путало.
fn widget_menu() -> Vec<(String, MenuAct)> {
    let mut v = Vec::new();
    // НЕ ДОБАВЛЯТЬ на macOS «Показать на рабочем столе» (даже ради одинаковых меню на всех системах):
    // там виджет — системный (WidgetKit), его ставят сами через «Изменить виджеты» на рабочем столе,
    // а из программы его не показать. Пункт вёл бы к отдельному окну-виджету, которое на Маке лишнее.
    if !cfg!(target_os = "macos") {
        v.push(("Показать на рабочем столе".to_string(), MenuAct::WidgetShow));
        v.push((String::new(), MenuAct::Sep));
    }
    for (i, s) in crate::widget_look::STYLES.iter().enumerate() {
        v.push((format!("Стиль: {}", s.name()), MenuAct::WidgetStyle(i as u8)));
    }
    v.push((String::new(), MenuAct::Sep));
    v.push(("Размер: маленький".into(), MenuAct::WidgetSize(0)));
    v.push(("Размер: средний".into(), MenuAct::WidgetSize(1)));
    v.push((String::new(), MenuAct::Sep));
    v.push(("Анимация виджета".into(), MenuAct::WidgetAnim));
    v
}

/// Меню «Лимиты ИИ» — три раздела через черту, без пунктов, спорящих друг с другом.
/// Сверху «Медкарта расхода ИИ». Потом за какими агентами следить — ОДИН выбор (снять всех нельзя,
/// и он же решает, чьи цифры в плашке, в числе у значка и в уведомлениях). Внизу значок в панели и то,
/// что бывает только при нём: число рядом (одно или у каждого — лишь когда агентов больше одного;
/// какой лимит — самый заполненный, 5 часов или неделя) и уведомления.
fn limits_menu() -> Vec<(String, MenuAct)> {
    let mut v = vec![("Медкарта расхода ИИ".to_string(), MenuAct::Analytics), (String::new(), MenuAct::Sep)];
    v.push((format!("Агенты: {} и {}", crate::tray::AGENTS[0], crate::tray::AGENTS[1]), MenuAct::TrayAgents(0)));
    for (i, a) in crate::tray::AGENTS.iter().enumerate() {
        v.push((format!("Агенты: только {a}"), MenuAct::TrayAgents(i as u8 + 1)));
    }
    if crate::tray::SUPPORTED {
        v.push((String::new(), MenuAct::Sep));
        let item = if cfg!(target_os = "macos") {
            "Значок в строке меню"
        } else if cfg!(windows) {
            "Значок в области уведомлений"
        } else {
            "Значок в панели"
        };
        v.push((item.to_string(), MenuAct::Tray));
        // число и уведомления — дело значка: без него их некому показывать
        if crate::tray::enabled() {
            // на Windows у значка одно место под число — «у каждого своё» там не показать
            if crate::tray::agents_choice() == 0 && !cfg!(windows) {
                v.push((String::new(), MenuAct::Sep));
                v.push(("Число у значка: одно, у кого больше".to_string(), MenuAct::TrayNum(0)));
                v.push(("Число у значка: у каждого агента своё".to_string(), MenuAct::TrayNum(1)));
            }
            v.push((String::new(), MenuAct::Sep));
            v.push(("Лимит в числе: самый заполненный".to_string(), MenuAct::TrayWin(0)));
            v.push(("Лимит в числе: 5 часов".to_string(), MenuAct::TrayWin(1)));
            v.push(("Лимит в числе: неделя".to_string(), MenuAct::TrayWin(2)));
            v.push((String::new(), MenuAct::Sep));
            v.push(("Уведомлять о лимитах (80 %, 95 %, сброс)".to_string(), MenuAct::LimitsNotify));
            v.push((String::new(), MenuAct::Sep));
            v.push(("Картинка в плашке".to_string(), MenuAct::TrayPic));
            v.push(("Анимация в плашке".to_string(), MenuAct::TrayAnim));
            // текста рядом со значком на Windows нет — точкам там негде быть
            if !cfg!(windows) {
                v.push(("Точки сессий у значка".to_string(), MenuAct::TrayDots));
            }
            // на macOS значок красит система (под светлую и тёмную строку меню) — выбирать нечего
            if !cfg!(target_os = "macos") {
                v.push(("Чёрный кот на значке (для светлой панели)".to_string(), MenuAct::TrayBlack));
            }
        }
    }
    v
}

/// Высота пункта меню в логических пикселях: черта ниже обычной строки.
fn menu_item_h(act: MenuAct) -> i32 {
    if act == MenuAct::Sep {
        9
    } else {
        24
    }
}

/// Что окно просит сделать у программы (то, что не касается самого рисования).
#[derive(Clone, Debug)]
pub enum Cmd {
    Quit,
    Minimize,
    /// развернуть / вернуть размер (картинка крупнее до размера экрана)
    Maximize,
    DragWindow,
    /// «Проверить всё» по кнопке: все проверки и замер скорости
    RunChecks,
    /// проверить без замера скорости (включили показатель)
    Recheck,
    RunSpeed,
    RunFix {
        id: String,
        label: String,
        arg: Option<String>,
    },
    CopyText(String),
    OpenResume(String),
    TextMode,
    ArtClick(i32, i32),
    /// Сохранить открытую справку картинкой (рисует и пишет файл программа, см. `Ui::spravka_png`).
    SaveSpravka,
    /// Прочитать журналы агентов для «Медкарты расхода» (в фоне; ответ — `Ui::analytics_ready`).
    LoadAnalytics,
    /// Значок в панели включили или выключили: привести автозапуск и сам значок в порядок.
    TrayChanged,
    /// Открыть виджет на рабочем столе (если ещё не открыт).
    ShowWidget,
    /// Сменили вид или размер виджета (macOS: перерисовать картинки для WidgetKit).
    WidgetChanged,
    /// Сменили язык: заголовок окна, виджет macOS.
    LangChanged,
    /// Строку велели игнорировать (или перестать): пересчитать итог, кота, экраны.
    IgnoreChanged,
    /// Анимацию картинки включили или выключили.
    AnimChanged,
}

/// Открытая «Справка от Мяудоктора»: текст и готовая раскладка листа.
struct SpravkaState {
    doc: spravka::Doc,
    page: spravka::Page,
    /// Some — это не справка, а «Медкарта расхода ИИ» (тот же лист, прокрутка и кнопки)
    analytics: Option<spravka::Analytics>,
}

/// Строка списка «⋯» у реплики, когда бед нет.
const NO_PROBLEMS: &str = "Проблем нет — всё в порядке";

/// Всплывающая подсказка: текст и где стояла мышь.
struct Tip {
    text: String,
    x: i32,
    y: i32,
}

/// Через сколько наведение превращается в подсказку.
const TIP_DELAY: Duration = Duration::from_millis(600);

struct Dialog {
    head: String,
    body: String,
    yes_label: Option<String>,
    no_label: String,
    fix: Option<(String, String, Option<String>)>,
    /// Та же починка вручную — команда для терминала (с кнопкой «Копировать команду»).
    cmd: Option<String>,
}

/// Окно выбора цвета (кольцо оттенков, внутри — квадрат насыщенности и яркости, справа — образец и готовые цвета).
/// Открывается действием, у которого аргумент — «color?»; по «ОК» действие запускается с аргументом «rrggbb».
struct Picker {
    /// оттенок 0..360, насыщенность и яркость 0..1
    hue: f32,
    sat: f32,
    val: f32,
    /// действие, которое получит цвет: (код, подпись)
    fix: (String, String),
    /// что тянут мышью: 1 — кольцо, 2 — квадрат
    drag: u8,
}

/// Готовые цвета в окне выбора (как «основные цвета» в старом окне Windows).
const PICK_PRESETS: [u32; 12] =
    [0xFFFFFF, 0xC2C2C2, 0xA8E0FF, 0x4FC3F7, 0x7E57C2, 0xFF70B0, 0xFF5252, 0xFF9800, 0xFFEB3B, 0x66BB6A, 0x26A69A, 0xFFE0B2];

/// Где что в окне выбора цвета (в пикселях окна).
#[derive(Clone, Copy)]
struct PickGeo {
    win: Rect,
    /// центр кольца, внешний и внутренний радиусы
    cx: i32,
    cy: i32,
    r_out: i32,
    r_in: i32,
    square: Rect,
    sample: Rect,
    presets: [Rect; 12],
    ok: Rect,
    cancel: Rect,
}

/// HSV (оттенок 0..360, насыщенность и яркость 0..1) → 0xRRGGBB.
fn hsv_rgb(h: f32, s: f32, v: f32) -> u32 {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let f = |t: f32| ((t + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (f(r) << 16) | (f(g) << 8) | f(b)
}

/// 0xRRGGBB → HSV (оттенок 0..360).
fn rgb_hsv(rgb: u32) -> (f32, f32, f32) {
    let (r, g, b) = (((rgb >> 16) & 255) as f32 / 255.0, ((rgb >> 8) & 255) as f32 / 255.0, (rgb & 255) as f32 / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let d = mx - mn;
    let h = if d == 0.0 {
        0.0
    } else if mx == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if mx == 0.0 { 0.0 } else { d / mx }, mx)
}

#[derive(Clone, Copy)]
struct SpeedLive {
    phase: SpeedPhase,
    fraction: f64,
}

pub struct Gfx {
    pub fonts: Fonts,
    pub icons: Icons,
}

struct St {
    k: i32,
    w: i32,
    h: i32,
    art_w: i32,
    art_h: i32,
    checks: Vec<Check>,
    speed_checks: Vec<Check>,
    rows: Vec<Check>,
    /// названия игнорируемых проверок (prefs::ignored), обновляются вместе со строками
    ignored: std::collections::HashSet<String>,
    tab: u8,
    sessions: Vec<Session>,
    checking: bool,
    last_check: Option<i64>,
    speed_vals: [Option<f64>; 3], // вниз, вверх, пинг
    speed_live: Option<SpeedLive>,
    balloon: String,
    avatar: Option<Pixmap>,
    log: Vec<String>,
    log_vis: bool,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    /// название проблемы, на пункте которой нажали в списке «⋯»: список мог перестроиться до отпускания,
    /// и номер пункта указал бы уже на другую беду
    pressed_problem: Option<String>,
    /// где кнопка строки, под которой открыт список её действий (`Popup::RowFixes`)
    fix_anchor: Rect,
    popup: Popup,
    dialog: Option<Dialog>,
    picker: Option<Picker>,
    scroll: [i32; 3], // таблица, журнал, справка
    spravka: Option<SpravkaState>,
    tip: Option<Tip>,
    drag: Option<(u8, i32, i32)>, // полоса, y мыши, сдвиг при нажатии
    /// третья ячейка строки состояния: части (0 — система, 1 — сетевой интерфейс, 2 — часы)
    status3: Vec<(u8, String)>,
    /// название и версия системы («Linux 7.0.0», «macOS 15.1»)
    os: String,
    /// сетевой интерфейс маршрута по умолчанию; пусто — не узнать, часть не показываем
    iface: String,
    /// анимация вкладок: прошлая вкладка и когда переключили
    tab_anim: Option<(u8, Instant)>,
    /// высота таблицы в логических пикселях (граница с журналом), None — по умолчанию
    split: Option<i32>,
    /// тянут границу: (y мыши при нажатии, высота таблицы тогда, в пикселях окна)
    split_drag: Option<(i32, i32)>,
    /// окно развёрнуто (картинка крупнее)
    maxed: bool,
}

#[derive(Clone)]
struct Geo {
    title: Rect,
    menubar: Rect,
    tools: [Rect; N_TABS + 3],
    frame: Rect,
    art: Rect,
    right: Rect,
    claude: Rect,
    balloon: Rect,
    tabs: Rect,
    speed: Rect,
    table: Rect,
    log: Rect,
    status: [Rect; 3],
}

/// Окно справки: рамка, заголовок, утопленная область с листом, полоса прокрутки, кнопки.
struct SpGeo {
    win: Rect,
    title: Rect,
    close: Rect,
    frame: Rect,
    view: Rect,
    bar: Rect,
    save: Rect,
    done: Rect,
}

impl St {
    /// Строки замера скорости для таблицы и итогов. «Пинг» из замера не показываем отдельной строкой, когда есть
    /// строка «Задержка сети»: это одно и то же измерение (задержка и джиттер до сервера замера), просто сделанное
    /// в другое время, — две строки с разными цифрами только путали. Пинг замера остаётся в строке скорости.
    fn speed_rows(&self) -> impl Iterator<Item = &Check> {
        // строка «Задержка сети» прячет «Пинг» замера, только если сама показывается (показатель не выключен)
        let has_latency = self.checks.iter().any(|c| c.title == "Задержка сети" && unit_on(c.unit));
        self.speed_checks.iter().filter(move |c| !(has_latency && c.title == crate::diag::SPEED_TITLES[0]))
    }

    /// Названия нынешних красных и жёлтых строк (игнорируемые уже «для сведения» — их тут нет).
    /// Нынешние беды для списка «⋯» у реплики: (название, статус, раздел), красные раньше жёлтых.
    fn problems(&self) -> Vec<(String, String, &'static str)> {
        let mut v: Vec<(String, String, &'static str)> = self
            .checks
            .iter()
            .chain(self.speed_rows())
            .filter(|c| matches!(c.status.as_str(), "bad" | "warn") && unit_on(c.unit) && !self.ignored.contains(&c.title))
            .map(|c| (c.title.clone(), c.status.clone(), c.key))
            .collect();
        v.sort_by_key(|p| p.1 != "bad");
        // повторы названий — долой, где бы они ни стояли (после сортировки они не обязательно соседи)
        let mut seen = std::collections::HashSet::new();
        v.retain(|p| seen.insert(p.0.clone()));
        v
    }

    /// Первый список строки: (номер действия, подпись, раскрывающийся ли это пункт «more»). В него идут действия
    /// после заголовка «menu» до первого «more» и сами пункты «more»; то, что стоит после каждого «more», — уже
    /// его второй список.
    fn first_list(&self, row: u16) -> Vec<(usize, String, bool)> {
        let Some(r) = self.rows.get(row as usize) else { return Vec::new() };
        let mut out = Vec::new();
        let mut inside = false;
        for (i, f) in r.fixes.iter().enumerate().skip(1) {
            if f.id == "more" {
                inside = true;
                out.push((i, f.label.clone(), true));
            } else if !inside {
                out.push((i, f.label.clone(), false));
            }
        }
        out
    }

    /// Второй список: действия после пункта «more» с номером `m` до следующего «more» (номер действия, подпись).
    fn more_list(&self, row: u16, m: u16) -> Vec<(usize, String)> {
        let Some(r) = self.rows.get(row as usize) else { return Vec::new() };
        if r.fixes.get(m as usize).is_none_or(|f| f.id != "more") {
            return Vec::new();
        }
        r.fixes.iter().enumerate().skip(m as usize + 1).take_while(|(_, f)| f.id != "more").map(|(i, f)| (i, f.label.clone())).collect()
    }

    /// Раскладка окна выбора цвета.
    fn pick_geo(&self) -> PickGeo {
        let k = self.k;
        let right = self.geo().right;
        let (w, h) = (372 * k, 318 * k);
        let x = (right.x + (right.w - w) / 2).clamp(4 * k, (self.w - w - 4 * k).max(4 * k));
        let y = (right.y + 110 * k).min(self.h - h - 10 * k).max(4 * k);
        let win = Rect::new(x, y, w, h);
        let (r_out, r_in) = (104 * k, 80 * k);
        let (cx, cy) = (x + 18 * k + r_out, y + 40 * k + r_out);
        // квадрат вписан в отверстие кольца с небольшим зазором
        let side = ((r_in - 6 * k) as f32 * std::f32::consts::SQRT_2) as i32;
        let square = Rect::new(cx - side / 2, cy - side / 2, side, side);
        let col = x + 18 * k + 2 * r_out + 18 * k;
        let sample = Rect::new(col, y + 40 * k, w - (col - x) - 18 * k, 46 * k);
        let cell = 26 * k;
        let mut presets = [Rect::default(); 12];
        for (i, p) in presets.iter_mut().enumerate() {
            *p = Rect::new(col + (i as i32 % 4) * (cell + 4 * k), sample.bottom() + 34 * k + (i as i32 / 4) * (cell + 4 * k), cell, cell);
        }
        let by = win.bottom() - 14 * k - 28 * k;
        let cancel = Rect::new(win.right() - 14 * k - 100 * k, by, 100 * k, 28 * k);
        let ok = Rect::new(cancel.x - 10 * k - 100 * k, by, 100 * k, 28 * k);
        PickGeo { win, cx, cy, r_out, r_in, square, sample, presets, ok, cancel }
    }

    fn problem_titles(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .checks
            .iter()
            .chain(self.speed_rows())
            .filter(|c| matches!(c.status.as_str(), "bad" | "warn") && unit_on(c.unit) && !self.ignored.contains(&c.title))
            .map(|c| c.title.clone())
            .collect();
        v.dedup();
        v
    }

    /// Надпись кнопки «Игнорировать всё»: есть беды — игнорировать их, нет, но что-то игнорируется — вернуть.
    fn ignore_all_label(&self) -> Option<&'static str> {
        if !self.problem_titles().is_empty() {
            Some("Игнорировать всё")
        } else if !self.ignored.is_empty() {
            Some("Вернуть всё")
        } else {
            None
        }
    }

    fn sp_geo(&self) -> SpGeo {
        let k = self.k;
        let sb = 17 * k;
        let pw = (spravka::W * k).min(self.w - 24 * k - sb - 20 * k).max(300 * k);
        let win_w = pw + sb + 20 * k;
        let win_h = (self.h - 20 * k).min(1000 * k);
        let win = Rect::new((self.w - win_w) / 2, (self.h - win_h) / 2, win_w, win_h);
        let title = Rect::new(win.x + 3 * k, win.y + 3 * k, win.w - 6 * k, 22 * k);
        let close = Rect::new(title.right() - 20 * k, title.y + 2 * k, 18 * k, 18 * k);
        let done = Rect::new(win.right() - 12 * k - 110 * k, win.bottom() - 12 * k - 28 * k, 110 * k, 28 * k);
        let save = Rect::new(done.x - 10 * k - 220 * k, done.y, 220 * k, 28 * k);
        let top = title.bottom() + 8 * k;
        let frame = Rect::new(win.x + 8 * k, top, win.w - 16 * k, done.y - 10 * k - top);
        let inner = frame.inset(2 * k);
        let view = Rect::new(inner.x, inner.y, inner.w - sb, inner.h);
        let bar = Rect::new(view.right(), inner.y, sb, inner.h);
        SpGeo { win, title, close, frame, view, bar, save, done }
    }

    fn geo(&self) -> Geo {
        let k = self.k;
        let u = |n: i32| n * k;
        let (w, h) = (self.w, self.h);
        let wt = u(60);
        let tools = std::array::from_fn(|i| Rect::new(u(6), wt + i as i32 * u(48), u(44), u(44)));
        // рамка картинки — во всю высоту середины; если картинка ниже, она прижата к низу
        // (верх у картинки тёмный — пустое место над ней сливается с фоном)
        let frame = Rect::new(u(56), wt, self.art_w + u(4), h - wt - u(38));
        let art = Rect::new(frame.x + u(2), frame.bottom() - u(2) - self.art_h, self.art_w, self.art_h);
        let rx = frame.right() + u(6);
        let right = Rect::new(rx, wt, w - rx - u(6), frame.h);
        let mut y = wt;
        let claude = Rect::new(rx, y, right.w, u(64));
        y = claude.bottom() + u(6);
        let balloon = if self.balloon_visible() {
            let r = Rect::new(rx, y, right.w, u(56));
            y = r.bottom() + u(6);
            r
        } else {
            Rect::default()
        };
        let tabs = Rect::new(rx, y, right.w, u(46));
        y = tabs.bottom() + u(4);
        let speed = Rect::new(rx, y, right.w, u(30));
        y = speed.bottom() + u(6);
        let rest = right.bottom() - y;
        let (table, log) = if self.log_vis {
            let want = self.split.map(u).unwrap_or(rest * 62 / 100);
            let th = want.max(u(110)).min(rest - u(70));
            (Rect::new(rx, y, right.w, th), Rect::new(rx, y + th + u(6), right.w, rest - th - u(6)))
        } else {
            (Rect::new(rx, y, right.w, rest), Rect::default())
        };
        let sy = h - u(30);
        let (w3, w2) = (u(230), u(330));
        let status = [
            Rect::new(u(4), sy, w - u(8) - w3 - w2 - u(6) - u(14), u(26)),
            Rect::new(w - u(18) - w3 - u(3) - w2, sy, w2, u(26)),
            Rect::new(w - u(18) - w3, sy, w3, u(26)),
        ];
        Geo {
            title: Rect::new(0, 0, w, u(30)),
            menubar: Rect::new(0, u(30), w, u(24)),
            tools,
            frame,
            art,
            right,
            claude,
            balloon,
            tabs,
            speed,
            table,
            log,
            status,
        }
    }

    fn balloon_visible(&self) -> bool {
        !self.balloon.is_empty()
    }

    fn main_session(&self) -> Option<&Session> {
        self.sessions.iter().find(|s| s.live).or_else(|| self.sessions.first())
    }

    fn table_rows(&self) -> i32 {
        self.rows.len() as i32
    }

    fn scroll_max(&self, id: u8) -> i32 {
        let g = self.geo();
        let k = self.k;
        if id == 2 {
            return self.spravka.as_ref().map_or(0, |sp| (sp.page.h - self.sp_geo().view.h).max(0));
        }
        if id == 0 {
            let view = g.table.h - 4 * k - 22 * k;
            whole_lines(self.table_rows() * 26 * k - view, 26 * k)
        } else {
            let view = g.log.h - 4 * k;
            whole_lines(self.log.len() as i32 * 16 * k + 4 * k - view, 16 * k)
        }
    }
}

/// Прокрутка до конца — на целое число строк: верхняя строка видна целиком, а не срезанной.
fn whole_lines(over: i32, line: i32) -> i32 {
    if over <= 0 {
        0
    } else {
        (over + line - 1) / line * line
    }
}

/// Смешать два цвета 0xRRGGBB: t = 0 — a, t = 1 — b.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        ((x + (y - x) * t.clamp(0.0, 1.0)).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Раскладка окна, общая с Python-версией: ui.json в папке настроек (prefs.rs).
fn ui_file() -> serde_json::Value {
    crate::prefs::load()
}

fn save_ui(split: Option<i32>, log: bool) {
    crate::prefs::update(|v| {
        if let Some(s) = split {
            v["split"] = serde_json::json!(s);
        }
        v["log"] = serde_json::json!(log);
    });
}

/// Длительность анимации переключения вкладок.
const TAB_ANIM: std::time::Duration = std::time::Duration::from_millis(90);

// ───────────────────────────── Ui ─────────────────────────────

pub struct Ui {
    g: Gfx,
    st: St,
    hits: Vec<(Rect, Hit)>,
    hits_ok: bool,
    hover_since: Option<Instant>,
    /// реплика на тычок: (когда сказал, что было в облачке до неё, сама реплика)
    quip: Option<(Instant, String, String)>,
    mouse: (i32, i32),
    dirty: Vec<Rect>,
    pub w: i32,
    pub h: i32,
    pub art: Rect,
}

impl Ui {
    /// k — во сколько раз увеличить «логические» пиксели (масштаб экрана),
    /// art_w/art_h — размер картинки в пикселях окна (клетки × масштаб).
    /// Идёт анимация (переключение вкладок) — окну стоит рисовать чаще.
    pub fn animating(&self) -> bool {
        self.st.tab_anim.is_some()
    }

    pub fn k(&self) -> i32 {
        self.st.k
    }

    /// Размер окна для картинки art_w×art_h при масштабе k.
    pub fn size_for(k: i32, art_w: i32, art_h: i32) -> (i32, i32) {
        let u = |n: i32| n * k.max(1);
        (u(56) + art_w + u(4) + u(6) + u(600) + u(6), u(60) + (art_h + u(4)).max(Self::MIN_BODY * k.max(1)) + u(6) + u(32))
    }

    /// Высота середины окна не меньше этой (×k): столбик из 10 кнопок слева (10×48−4)
    /// и справа — Claude, облачко, вкладки, скорость, хотя бы 3 строки таблицы и журнал.
    pub const MIN_BODY: i32 = 480;

    /// Окно w×h (не меньше нужного картинке art_w×art_h): лишнее место забирает правая часть.
    pub fn resize(&mut self, w: i32, h: i32, art_w: i32, art_h: i32, maxed: bool) {
        let (mw, mh) = Ui::size_for(self.st.k, art_w, art_h);
        let (w, h) = (w.max(mw), h.max(mh));
        self.st.art_w = art_w;
        self.st.art_h = art_h;
        self.st.w = w;
        self.st.h = h;
        self.st.maxed = maxed;
        self.st.popup = Popup::None;
        self.st.tip = None;
        // раскладка сменилась — что было под мышью, уже не там; подсказку не показываем, пока мышь не сдвинется
        self.st.hover = None;
        self.hover_since = None;
        self.w = w;
        self.h = h;
        self.art = self.st.geo().art;
        self.dirty.clear();
        self.invalidate_all();
    }

    pub fn new(k: i32, art_w: i32, art_h: i32) -> Ui {
        let k = k.max(1);
        let (w, h) = Ui::size_for(k, art_w, art_h);
        let mut st = St {
            k,
            w,
            h,
            art_w,
            art_h,
            checks: Vec::new(),
            speed_checks: Vec::new(),
            ignored: Default::default(),
            rows: Vec::new(),
            tab: 0,
            sessions: Vec::new(),
            checking: true,
            last_check: None,
            speed_vals: [None; 3],
            speed_live: None,
            balloon: "Проверяю…".into(),
            avatar: None,
            // журнал прошлых запусков — сверху, чтобы действия не терялись при перезапуске (например, после обновления)
            log: {
                let mut v = if std::env::var_os("UI_SHOT").is_some() { Vec::new() } else { journal_tail(40) };
                if !v.is_empty() {
                    v.push("──── новый запуск ────".into());
                }
                v
            },
            log_vis: ui_file().get("log").and_then(|v| v.as_bool()).unwrap_or(true),
            hover: None,
            pressed: None,
            pressed_problem: None,
            fix_anchor: Rect::default(),
            picker: None,
            popup: Popup::None,
            dialog: None,
            scroll: [0; 3],
            spravka: None,
            tip: None,
            drag: None,
            status3: Vec::new(),
            os: os_label(),
            iface: default_iface(),
            tab_anim: None,
            split: ui_file().get("split").and_then(|v| v.as_i64()).map(|v| v as i32),
            split_drag: None,
            maxed: false,
        };
        st.status3 = Vec::new();
        let art = st.geo().art;
        let mut ui = Ui {
            g: Gfx { fonts: Fonts::new(), icons: Icons::new() },
            st,
            hits: Vec::new(),
            hits_ok: false,
            hover_since: None,
            quip: None,
            mouse: (0, 0),
            dirty: vec![Rect::new(0, 0, w, h)],
            w,
            h,
            art,
        };
        ui.tick_second();
        ui.log("Аптечка запущена.");
        ui
    }

    // ───── рисование ─────

    fn with_p<R>(&mut self, c: &mut Canvas, rec: bool, f: impl FnOnce(&mut P) -> R) -> (R, Vec<(Rect, Hit)>) {
        let geo = self.st.geo();
        let mut hits = Vec::new();
        let r = {
            let mut p = P { c, g: &mut self.g, s: &self.st, geo, hits: if rec { Some(&mut hits) } else { None } };
            f(&mut p)
        };
        (r, hits)
    }

    /// Пересчитать области нажатий (прогоном рисования по пустому холсту).
    fn relayout(&mut self) {
        let mut c = Canvas::none();
        let ((), hits) = self.with_p(&mut c, true, |p| {
            p.base();
            p.overlay();
        });
        self.hits = hits;
        self.hits_ok = true;
    }

    fn ensure_hits(&mut self) {
        if !self.hits_ok {
            self.relayout();
        }
    }

    /// Нарисовать всё окно (в пределах c.clip), включая всплывающее поверх.
    pub fn paint(&mut self, c: &mut Canvas) {
        self.with_p(c, false, |p| {
            p.base();
            p.overlay();
        });
    }

    /// Только всплывающее (меню, окно вопроса): поверх картинки, когда она обновилась.
    pub fn paint_overlay(&mut self, c: &mut Canvas) {
        self.with_p(c, false, |p| p.overlay());
    }

    pub fn overlay_rect(&mut self) -> Rect {
        let mut c = Canvas::none();
        let (r, _) = self.with_p(&mut c, false, |p| p.overlay_rect());
        r
    }

    /// Пустое место в рамке над картинкой (окно выше картинки): туда тянем провода — верхний ряд картинки.
    pub fn art_void(&self) -> Rect {
        let g = self.st.geo();
        let top = g.frame.y + 2 * self.st.k;
        Rect::new(g.art.x, top, g.art.w, g.art.y - top)
    }

    pub fn take_dirty(&mut self) -> Vec<Rect> {
        std::mem::take(&mut self.dirty)
    }

    pub fn has_dirty(&self) -> bool {
        !self.dirty.is_empty()
    }

    fn invalidate(&mut self, r: Rect) {
        self.hits_ok = false;
        if !r.is_empty() {
            self.dirty.push(r);
        }
    }

    fn invalidate_all(&mut self) {
        let r = Rect::new(0, 0, self.w, self.h);
        self.invalidate(r);
    }

    fn invalidate_right(&mut self) {
        let r = self.st.geo().right;
        // правая колонка могла сдвинуться (облачко) — перерисуем её целиком
        self.invalidate(r);
    }

    // ───── данные ─────

    pub fn set_avatar(&mut self, pm: Pixmap) {
        self.st.avatar = box_scale(&pm, (52 * self.st.k) as u32);
        let r = self.st.geo().balloon;
        self.invalidate(r);
    }

    /// Каждое нажатие кнопки и пункта меню — в журнал (название — то же, что читает экранный диктор).
    /// Не пишем: прокрутку, вкладки, строки таблицы, открытие меню, кота; починки пишет сама починка.
    fn log_action(&mut self, h: Hit) {
        if matches!(h, Hit::ScrollUp(_) | Hit::ScrollDown(_) | Hit::Tab(_) | Hit::Row(_) | Hit::Menu(_) | Hit::Art | Hit::Fix(_)) {
            return;
        }
        if let Some((A11yRole::Button | A11yRole::MenuItem, name)) = self.a11y_label(h) {
            self.log(&format!("Нажато: «{}»", crate::i18n::tr(&name)));
        }
    }

    pub fn log(&mut self, text: &str) {
        let t = localtime(now_secs());
        let line = format!("[{:02}:{:02}:{:02}] {}", t.hour, t.min, t.sec, text);
        journal_append(&line);
        let at_end = self.st.scroll[1] >= self.st.scroll_max(1);
        eprintln!("[окно] {text}");
        self.st.log.push(line);
        if self.st.log.len() > LOG_MAX {
            let extra = self.st.log.len() - LOG_MAX;
            self.st.log.drain(..extra);
        }
        if at_end {
            self.st.scroll[1] = self.st.scroll_max(1);
        }
        let r = self.st.geo().log;
        self.invalidate(r);
    }

    /// Реплика кота на тычок: показывается ненадолго, потом облачко возвращается к прежнему.
    pub fn quip(&mut self, text: &str) {
        let prev = match self.quip.take() {
            Some((_, prev, shown)) if self.st.balloon == shown => prev,
            _ => self.st.balloon.clone(),
        };
        self.say(text);
        self.quip = Some((Instant::now(), prev, text.to_string()));
    }

    /// Сообщение кота в облачке (как say() в Python).
    pub fn say(&mut self, text: &str) {
        if self.st.balloon != text {
            self.st.balloon = text.to_string();
        }
        self.invalidate_right();
    }

    pub fn set_checking(&mut self, on: bool) {
        self.st.checking = on;
        let g = self.st.geo();
        self.invalidate(g.status[0]);
        self.invalidate(g.table);
    }

    fn rebuild_rows(&mut self) {
        // нажатие на пункт списка действий переживает обновление проверок (они приходят каждые несколько секунд,
        // а во время круга — по нескольку раз в секунду): запоминаем сам пункт и после перестройки находим его заново
        let pressed_item = match self.st.pressed {
            Some(Hit::FixItem(i, j)) => self.st.rows.get(i as usize).and_then(|r| r.fixes.get(j as usize).map(|f| (r.title.clone(), f.clone()))),
            _ => None,
        };
        // строки перестраиваются (пришли новые проверки) — начатое нажатие на кнопку строки отменяется:
        // кнопка по номеру строки указала бы уже на другую починку
        if matches!(self.st.pressed, Some(Hit::Fix(_)) | Some(Hit::FixItem(..)) | Some(Hit::Ignore(_)) | Some(Hit::Row(_))) {
            self.st.pressed = None;
        }
        // список действий строки открыт по её номеру: после перестройки найдём ту же строку по названию, а открытый
        // второй список — по подписи его пункта (закрывать списки на каждое обновление нельзя)
        let open = match self.st.popup {
            Popup::RowFixes(i) => self.st.rows.get(i as usize).map(|r| (r.title.clone(), None)),
            Popup::RowMore(i, m) => self.st.rows.get(i as usize).map(|r| (r.title.clone(), r.fixes.get(m as usize).map(|f| f.label.clone()))),
            _ => None,
        };
        let listed = matches!(self.st.popup, Popup::RowFixes(_) | Popup::RowMore(..));
        let before = if listed { self.overlay_rect() } else { Rect::default() };
        self.rebuild_rows_inner();
        if listed {
            let row =
                open.as_ref().and_then(|(t, _)| self.st.rows.iter().position(|r| r.title == *t && r.fixes.first().is_some_and(|f| f.id == "menu")));
            self.st.popup = match (row, open.and_then(|(_, label)| label)) {
                (Some(i), Some(label)) => match self.st.rows[i].fixes.iter().position(|f| f.id == "more" && f.label == label) {
                    Some(m) => Popup::RowMore(i as u16, m as u16),
                    None => Popup::RowFixes(i as u16),
                },
                (Some(i), None) => Popup::RowFixes(i as u16),
                (None, _) => Popup::None,
            };
            // состав списков мог смениться — перерисовать и прежнее место, и новое
            let after = self.overlay_rect();
            self.invalidate(before);
            self.invalidate(after);
            if self.st.popup == Popup::None {
                self.invalidate_popup_anchors();
            }
        }
        if let Some((title, fix)) = pressed_item {
            self.st.pressed = self.st.rows.iter().enumerate().find_map(|(i, r)| {
                let j =
                    (r.title == title).then(|| r.fixes.iter().position(|f| f.id == fix.id && f.arg == fix.arg && f.label == fix.label)).flatten()?;
                Some(Hit::FixItem(i as u16, j as u16))
            });
        }
    }

    fn rebuild_rows_inner(&mut self) {
        self.st.ignored = crate::prefs::ignored();
        if self.st.tab == SETTINGS_TAB {
            self.st.rows = settings_rows();
            let m = self.st.scroll_max(0);
            self.st.scroll[0] = self.st.scroll[0].clamp(0, m);
            return;
        }
        let group = CATS.get(self.st.tab as usize).map(|c| c.key()).unwrap_or("net");
        let rank = |s: &str| match s {
            "bad" => 0,
            "warn" => 1,
            "ok" => 2,
            _ => 3,
        };
        let mut rows: Vec<Check> = self.st.checks.iter().chain(self.st.speed_rows()).filter(|c| c.key == group && unit_on(c.unit)).cloned().collect();
        rows.sort_by_key(|c| rank(&c.status));
        self.st.rows = rows;
        let m = self.st.scroll_max(0);
        self.st.scroll[0] = self.st.scroll[0].clamp(0, m);
    }

    fn all_checks(&self) -> impl Iterator<Item = &Check> {
        self.st.checks.iter().chain(self.st.speed_rows())
    }

    /// Пришёл новый прогон проверок. full_log — записать каждую проверку в журнал.
    pub fn set_checks(&mut self, checks: Vec<Check>, full_log: bool) {
        if full_log {
            // в журнал — только то, что требует внимания: 70 строк «… OK» уносили вверх действия человека
            // (удаление копий, починки), и казалось, что их в журнале нет
            for r in checks.iter().filter(|r| matches!(r.status.as_str(), "warn" | "bad")) {
                let mark = if r.status == "bad" { "ОШИБКА:" } else { "внимание:" };
                // части — переводом по отдельности (i18n.rs): склеенную строку журнала в таблице не найти
                self.log(&format!("{}... {} {}", crate::i18n::tr(&r.title), mark, crate::i18n::tr(&r.value)).replace("  ", " "));
            }
        } else {
            let changes: Vec<String> = checks
                .iter()
                .filter(|n| self.st.checks.iter().find(|o| o.title == n.title).is_some_and(|o| o.status != n.status))
                .filter(|n| n.status != "checking")
                .map(|n| {
                    let word = match n.status.as_str() {
                        "ok" => "в порядке",
                        "warn" => "внимание",
                        "bad" => "беда",
                        _ => "для сведения",
                    };
                    format!("{} — {}: {}", n.title, word, n.value)
                })
                .collect();
            for ch in changes {
                self.log(&ch);
            }
        }
        self.st.checks = checks;
        self.st.checking = false;
        self.st.last_check = Some(now_secs());
        let real: Vec<&Check> = self.all_checks().filter(|c| c.status != "info").collect();
        let bad = real.iter().filter(|c| c.status == "bad").count();
        let warn = real.iter().filter(|c| c.status == "warn").count();
        if full_log {
            self.log(&format!("Готово. Проблем: {bad}, предупреждений: {warn}."));
        }
        self.rebuild_rows();
        self.update_mood();
        self.invalidate_all_but_art();
    }

    fn invalidate_all_but_art(&mut self) {
        let g = self.st.geo();
        self.invalidate(g.right);
        self.invalidate(Rect::new(0, g.status[0].y, self.w, g.status[0].h));
    }

    /// Фраза кота по худшей проверке (как _update_mood в gui_xp.py).
    fn update_mood(&mut self) {
        let all: Vec<&Check> = self.all_checks().collect();
        for st in ["bad", "warn"] {
            let items: Vec<&&Check> = all.iter().filter(|r| r.status == st).collect();
            if let Some(r) = items.first() {
                let pre = if st == "bad" { "Мур! Беда:" } else { "Хм…" };
                // «Системный прокси» → «системный прокси», но названия (OBS, VPN, Firefox) не трогаем
                let mut name = r.title.chars();
                let (c0, c1) = (r.title.chars().next(), r.title.chars().nth(1));
                // по-английски не меняем: строчное название не нашлось бы в таблице перевода (i18n.rs)
                let common = crate::i18n::lang() == crate::i18n::Lang::Ru
                    && c0.is_some_and(|c| ('А'..='Я').contains(&c) || c == 'Ё')
                    && c1.is_some_and(char::is_lowercase);
                let lower: String = if common {
                    name.next().map(|c| c.to_lowercase().collect::<String>()).unwrap_or_default() + name.as_str()
                } else {
                    r.title.clone()
                };
                let msg = mood_phrase(pre, &lower, &r.value, r.fixes.first().map(|f| f.label.as_str()), items.len() - 1);
                self.say(&msg);
                return;
            }
        }
        let live = self.st.sessions.iter().any(|s| s.live);
        let msg = ok_phrase(live);
        self.say(&msg);
    }

    pub fn set_sessions(&mut self, ss: Vec<Session>) {
        // сравниваем всё, что видно (и название: его могли исправить или скрыть в нём ключ)
        let same = ss.len() == self.st.sessions.len()
            && ss
                .iter()
                .zip(&self.st.sessions)
                .all(|(a, b)| a.id == b.id && a.status == b.status && a.live == b.live && a.title == b.title && a.cwd == b.cwd && a.agent == b.agent);
        if same {
            return;
        }
        // список поменялся — нажатие на кнопку сессии по номеру отменяем
        if matches!(self.st.pressed, Some(Hit::SessionCopy(_)) | Some(Hit::SessionOpen(_))) {
            self.st.pressed = None;
        }
        let was_live = self.st.sessions.iter().any(|s| s.live);
        self.st.sessions = ss;
        let g = self.st.geo();
        self.invalidate(g.claude);
        if self.st.popup == Popup::Sessions {
            let r = self.overlay_rect();
            self.invalidate(r);
        }
        // если кот говорит про Клода устаревшее — обновить фразу
        let live = self.st.sessions.iter().any(|s| s.live);
        if live != was_live && OK_CLAUDE_ON.iter().chain(OK_CLAUDE_OFF.iter()).any(|m| *m == self.st.balloon) {
            let msg = ok_phrase(live);
            self.say(&msg);
        }
    }

    pub fn start_speed(&mut self) {
        self.st.speed_live = Some(SpeedLive { phase: SpeedPhase::Ping, fraction: 0.0 });
        self.st.speed_vals = [None; 3];
        self.say("Меряю скорость: пинг, скачивание и отдачу…");
        self.log("Измеряю скорость…");
        let r = self.st.geo().speed;
        self.invalidate(r);
    }

    /// Ничего не происходит: нет открытого меню, окна подтверждения и замера скорости — можно перезапуститься.
    pub fn is_idle(&self) -> bool {
        matches!(self.st.popup, Popup::None) && self.st.dialog.is_none() && !self.is_speed_running()
    }

    pub fn is_speed_running(&self) -> bool {
        self.st.speed_live.is_some()
    }

    pub fn speed_progress(&mut self, p: SpeedProgress) {
        let idx = match p.phase {
            SpeedPhase::Down => 0,
            SpeedPhase::Up => 1,
            SpeedPhase::Ping => 2,
        };
        if p.phase == SpeedPhase::Ping {
            if p.ping_ms.is_some() {
                self.st.speed_vals[2] = p.ping_ms;
            }
        } else {
            self.st.speed_vals[idx] = Some(p.mbps);
        }
        self.st.speed_live = Some(SpeedLive { phase: p.phase, fraction: p.fraction });
        let r = self.st.geo().speed;
        self.invalidate(r);
    }

    pub fn speed_done(&mut self, res: Vec<Check>) {
        self.st.speed_live = None;
        let num = |t: &str| res.iter().find(|c| c.title == t).and_then(|c| c.value.split_whitespace().next()?.parse::<f64>().ok());
        self.st.speed_vals = [num("Скорость ↓ скачивание"), num("Скорость ↑ отдача"), num("Пинг")];
        for c in &res {
            self.log(&format!("{}... {}", crate::i18n::tr(&c.title), crate::i18n::tr(&c.value)));
        }
        self.st.speed_checks = res;
        self.log("Скорость измерена.");
        self.rebuild_rows();
        self.update_mood();
        self.invalidate_all_but_art();
    }

    /// Строки замера скорости без записи в журнал (подхвачены из общего файла или устарели).
    pub fn set_speed_rows(&mut self, res: Vec<Check>) {
        let num = |t: &str| res.iter().find(|c| c.title == t).and_then(|c| c.value.split_whitespace().next()?.parse::<f64>().ok());
        self.st.speed_vals = [num("Скорость ↓ скачивание"), num("Скорость ↑ отдача"), num("Пинг")];
        self.st.speed_checks = res;
        self.rebuild_rows();
        self.update_mood();
        self.invalidate_all_but_art();
    }

    /// Значения скорости (вниз, вверх, пинг) для экрана в картинке.
    pub fn speed_values(&self) -> Option<(f64, f64, f64)> {
        let v = self.st.speed_vals;
        if self.st.speed_live.is_some() {
            return None;
        }
        Some((v[0]?, v[1]?, v[2]?))
    }

    pub fn fix_started(&mut self, label: &str) {
        let what = if crate::i18n::lang() == crate::i18n::Lang::Ru { label.to_lowercase() } else { label.to_string() };
        self.say(&format!("Лечу: {what}…"));
        self.log(&format!("Лечение: {label}…"));
    }

    pub fn fix_done(&mut self, ok: bool, msg: &str) {
        self.log(&format!("{}{}", if ok { "Вылечено: " } else { "Не вышло: " }, msg));
        self.say(&format!("{}{}", if ok { "Готово! " } else { "Не получилось :( " }, msg));
    }

    /// Раз в секунду: часы в строке состояния и обратный отсчёт.
    pub fn tick_second(&mut self) {
        // ошибка сохранения настроек — в журнал окна, не только в stderr
        if let Some(e) = crate::prefs::take_error() {
            self.log(&e);
        }
        let now = now_secs();
        let t = localtime(now);
        let s3 = status3_parts(&self.st.os, &self.st.iface, (t.hour, t.min, t.sec));
        let changed = s3 != self.st.status3;
        self.st.status3 = s3;
        if changed {
            let g = self.st.geo();
            self.invalidate(g.status[1].union(g.status[2]));
        }
    }

    pub fn demo_state(&mut self, speed_live: Option<(SpeedPhase, f64, f64)>) {
        if let Some((phase, mbps, fraction)) = speed_live {
            self.st.speed_vals = [Some(158.0), None, Some(172.0)];
            self.st.speed_vals[if phase == SpeedPhase::Up { 1 } else { 0 }] = Some(mbps);
            self.st.speed_live = Some(SpeedLive { phase, fraction });
        }
        self.invalidate_all();
    }

    // ───── мышь и клавиатура ─────

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
    }

    fn hit_rect(&self, h: Hit) -> Rect {
        self.hits.iter().rev().find(|(_, x)| *x == h).map(|(r, _)| *r).unwrap_or_default()
    }

    pub fn mouse_move(&mut self, x: i32, y: i32) {
        self.mouse = (x, y);
        self.ensure_hits();
        if let Some(part) = self.st.picker.as_ref().map(|p| p.drag).filter(|d| *d != 0) {
            self.pick_at(part, x, y);
            return;
        }
        if let Some((y0, th0)) = self.st.split_drag {
            let k = self.st.k;
            let th = (th0 + y - y0).max(110 * k);
            let new = Some(th / k);
            if new != self.st.split {
                self.st.split = new;
                self.st.scroll[0] = self.st.scroll[0].min(self.st.scroll_max(0));
                self.st.scroll[1] = self.st.scroll_max(1);
                self.invalidate_right();
            }
            return;
        }
        if let Some((id, y0, off0)) = self.st.drag {
            let max = self.st.scroll_max(id);
            let track = self.scroll_track(id);
            let thumb = self.thumb_len(id, track);
            let span = (track - thumb).max(1);
            let off = (off0 + (y - y0) * max / span).clamp(0, max);
            self.set_scroll(id, off);
            return;
        }
        let h = self.hit_at(x, y);
        if h == self.st.hover {
            return;
        }
        let (old, new) = (self.st.hover, h);
        self.st.hover = h;
        self.hide_tip();
        self.hover_since = h.and_then(|hh| self.tip_text(hh)).map(|_| Instant::now());
        for hh in [old, new].into_iter().flatten() {
            if matches!(hh, Hit::Block | Hit::Dismiss | Hit::Art | Hit::TitleDrag) {
                continue;
            }
            let r = self.hit_rect(hh);
            self.invalidate_keep_hits(r);
        }
        // при открытом меню наведение на другой пункт строки меню переключает его
        if let (Popup::Menu(cur), Some(Hit::Menu(i))) = (self.st.popup, new) {
            if cur != i {
                let before = self.overlay_rect();
                self.st.popup = Popup::Menu(i);
                let after = self.overlay_rect();
                self.invalidate(before);
                self.invalidate(after);
            }
        }
    }

    fn invalidate_keep_hits(&mut self, r: Rect) {
        if !r.is_empty() {
            self.dirty.push(r);
        }
    }

    pub fn mouse_leave(&mut self) {
        self.hide_tip();
        self.hover_since = None;
        if let Some(h) = self.st.hover.take() {
            let r = self.hit_rect(h);
            self.invalidate_keep_hits(r);
        }
    }

    fn scroll_track(&self, id: u8) -> i32 {
        if id == 2 {
            return self.st.sp_geo().bar.h - 2 * 17 * self.st.k;
        }
        let g = self.st.geo();
        let k = self.st.k;
        let r = if id == 0 { g.table } else { g.log };
        let top = if id == 0 { 22 * k } else { 0 };
        r.h - 4 * k - top - 2 * 17 * k
    }

    fn thumb_len(&self, id: u8, track: i32) -> i32 {
        let k = self.st.k;
        let g = self.st.geo();
        let (view, content) = if id == 2 {
            (self.st.sp_geo().view.h, self.st.spravka.as_ref().map_or(0, |sp| sp.page.h))
        } else if id == 0 {
            (g.table.h - 4 * k - 22 * k, self.st.table_rows() * 26 * k)
        } else {
            (g.log.h - 4 * k, self.st.log.len() as i32 * 16 * k + 4 * k)
        };
        if content <= view {
            return track.max(0);
        }
        (track * view / content.max(1)).max(17 * k).min(track)
    }

    fn set_scroll(&mut self, id: u8, off: i32) {
        let max = self.st.scroll_max(id);
        let off = off.clamp(0, max);
        let i = (id as usize).min(2);
        if self.st.scroll[i] != off {
            self.st.scroll[i] = off;
            let g = self.st.geo();
            let r = match id {
                0 => g.table,
                2 => self.st.sp_geo().frame,
                _ => g.log,
            };
            self.invalidate(r);
        }
    }

    pub fn wheel(&mut self, x: i32, y: i32, lines: f32) {
        let g = self.st.geo();
        let k = self.st.k;
        if self.st.spravka.is_some() {
            let cur = self.st.scroll[2];
            self.set_scroll(2, cur - (lines * 48.0 * k as f32) as i32);
            return;
        }
        // пока открыт список, колесо не крутит таблицу под ним: строки уехали бы из-под своего списка
        if self.st.popup != Popup::None {
            return;
        }
        let id = if g.table.contains(x, y) {
            0
        } else if self.st.log_vis && g.log.contains(x, y) {
            1
        } else {
            return;
        };
        let step = if id == 0 { 26 * k } else { 16 * k };
        let cur = self.st.scroll[id as usize];
        self.set_scroll(id, cur - (lines * step as f32 * 1.5) as i32);
    }

    pub fn mouse_down(&mut self, x: i32, y: i32) -> Vec<Cmd> {
        self.hide_tip();
        self.hover_since = None;
        self.ensure_hits();
        let h = self.hit_at(x, y);
        let mut cmds = Vec::new();
        // клик мимо открытого меню закрывает его
        if self.st.popup != Popup::None {
            let inside = matches!(
                h,
                Some(Hit::MenuItem(..))
                    | Some(Hit::SessionCopy(_))
                    | Some(Hit::SessionOpen(_))
                    | Some(Hit::Menu(_))
                    | Some(Hit::SessionsBtn)
                    | Some(Hit::Tool(TOOL_HEAL))
                    // список проблем у реплики кота: его пункты и сама кнопка «…» (без них нажатие на пункт
                    // считалось «мимо списка»: список закрывался, а переход не срабатывал)
                    | Some(Hit::Problem(_))
                    | Some(Hit::BalloonMore)
                    // список действий строки: его пункты и сама кнопка строки
                    | Some(Hit::FixItem(..))
            ) || matches!((h, self.st.popup), (Some(Hit::Fix(a)), Popup::RowFixes(b) | Popup::RowMore(b, _)) if a == b);
            if !inside {
                self.close_popup();
                if h != Some(Hit::Art) {
                    return cmds;
                }
            }
        }
        match h {
            Some(Hit::PickRing) | Some(Hit::PickSquare) => {
                let part = if h == Some(Hit::PickRing) { 1 } else { 2 };
                if let Some(p) = self.st.picker.as_mut() {
                    p.drag = part;
                }
                self.pick_at(part, x, y);
            }
            _ => {}
        }
        self.st.pressed_problem = match h {
            Some(Hit::Problem(i)) => self.st.problems().into_iter().nth(i as usize).map(|p| p.0),
            _ => None,
        };
        self.st.pressed = h;
        if h == Some(Hit::Split) {
            let th = self.st.geo().table.h;
            self.st.split_drag = Some((y, th));
            return cmds;
        }
        match h {
            Some(Hit::TitleDrag) => cmds.push(Cmd::DragWindow),
            Some(Hit::Art) => cmds.push(Cmd::ArtClick(x - self.art.x, y - self.art.y)),
            Some(Hit::Menu(i)) => self.toggle_popup(Popup::Menu(i)),
            Some(Hit::SessionsBtn) => self.toggle_popup(Popup::Sessions),
            Some(Hit::Tool(TOOL_HEAL)) => self.toggle_popup(Popup::Heal),
            Some(Hit::Thumb(id)) => {
                self.st.drag = Some((id, y, self.st.scroll[id as usize]));
            }
            Some(Hit::ScrollUp(id)) => {
                let cur = self.st.scroll[id as usize];
                self.set_scroll(id, cur - 26 * self.st.k);
            }
            Some(Hit::ScrollDown(id)) => {
                let cur = self.st.scroll[id as usize];
                self.set_scroll(id, cur + 26 * self.st.k);
            }
            Some(Hit::Track(id)) => {
                let thumb = self.hit_rect(Hit::Thumb(id));
                let page = match id {
                    0 => self.st.geo().table.h - 60 * self.st.k,
                    2 => self.st.sp_geo().view.h * 9 / 10,
                    _ => self.st.geo().log.h - 20 * self.st.k,
                };
                let cur = self.st.scroll[id as usize];
                self.set_scroll(id, if y < thumb.y { cur - page } else { cur + page });
            }
            _ => {}
        }
        if let Some(hh) = h {
            if !matches!(hh, Hit::Block | Hit::Dismiss | Hit::Art | Hit::TitleDrag) {
                let r = self.hit_rect(hh);
                self.invalidate_keep_hits(r);
            }
        }
        cmds
    }

    pub fn mouse_up(&mut self, x: i32, y: i32) -> Vec<Cmd> {
        self.ensure_hits();
        self.st.drag = None;
        if let Some(p) = self.st.picker.as_mut().filter(|p| p.drag != 0) {
            p.drag = 0;
            self.st.pressed = None;
            return Vec::new();
        }
        if self.st.split_drag.take().is_some() {
            // запоминаем, как в Python-версии (реальную высоту, с учётом ограничений)
            let th = self.st.geo().table.h / self.st.k;
            self.st.split = Some(th);
            save_ui(self.st.split, self.st.log_vis);
        }
        let down = self.st.pressed.take();
        let problem = self.st.pressed_problem.take();
        let up = self.hit_at(x, y);
        if let Some(d) = down {
            let r = self.hit_rect(d);
            self.invalidate_keep_hits(r);
        }
        if down.is_none() || down != up {
            return Vec::new();
        }
        let Some(mut h) = up else { return Vec::new() };
        // пункт списка проблем — по названию, на котором нажали, а не по номеру места
        if let (Hit::Problem(_), Some(title)) = (h, problem) {
            match self.st.problems().iter().position(|p| p.0 == title) {
                Some(i) => h = Hit::Problem(i as u8),
                None => {
                    self.close_popup();
                    return Vec::new();
                }
            }
        }
        self.activate(h)
    }

    /// Открыть именно этот список (или сменить один на другой), перерисовав и прежнее место, и новое.
    fn set_popup(&mut self, p: Popup) {
        let before = self.overlay_rect();
        self.st.popup = p;
        let after = self.overlay_rect();
        self.invalidate(before);
        self.invalidate(after);
        self.invalidate_popup_anchors();
    }

    fn toggle_popup(&mut self, p: Popup) {
        let before = self.overlay_rect();
        self.st.popup = if self.st.popup == p { Popup::None } else { p };
        let after = self.overlay_rect();
        self.invalidate(before);
        self.invalidate(after);
        self.invalidate_popup_anchors();
    }

    fn close_popup(&mut self) {
        if self.st.popup != Popup::None {
            let before = self.overlay_rect();
            self.st.popup = Popup::None;
            self.invalidate(before);
            self.invalidate_popup_anchors();
        }
    }

    /// Перерисовать всё, что выглядит «нажатым», пока открыт список: заголовки строки меню, кнопку «Сессии»
    /// и кнопку «Полечить». Окно рисует только изменившиеся участки: кнопку «Полечить» здесь забывали, и после
    /// щелчка мимо списка она оставалась вдавленной (заметили на macOS, но так было на всех системах).
    fn invalidate_popup_anchors(&mut self) {
        let g = self.st.geo();
        self.invalidate(g.menubar);
        self.invalidate(g.claude);
        self.invalidate(g.tools[TOOL_HEAL as usize]);
        self.invalidate(g.balloon);
    }

    fn set_tab(&mut self, i: u8) {
        if self.st.tab != i {
            self.st.tab_anim = Some((self.st.tab, Instant::now()));
            self.st.tab = i;
            self.st.scroll[0] = 0;
            self.rebuild_rows();
        }
        self.invalidate_right();
    }

    fn invalidate_toolbar(&mut self) {
        let g = self.st.geo();
        if let (Some(a), Some(b)) = (g.tools.first(), g.tools.last()) {
            self.invalidate(Rect::new(a.x, a.y, a.w, b.bottom() - a.y));
        }
    }

    fn toggle_log(&mut self) {
        self.st.log_vis = !self.st.log_vis;
        self.st.scroll[1] = self.st.scroll_max(1);
        save_ui(self.st.split, self.st.log_vis);
        self.invalidate_right();
        self.invalidate_toolbar();
        let g = self.st.geo();
        self.invalidate(g.tools[TOOL_LOG as usize]);
    }

    /// Окно подтверждения: что произойдёт и та же починка командой для терминала.
    fn open_fix(&mut self, id: &str, label: &str, arg: Option<String>) -> Vec<Cmd> {
        // действие просит цвет: сначала окно выбора, действие запустится по «ОК» с выбранным цветом
        if arg.as_deref() == Some("color?") {
            let (hue, sat, val) = rgb_hsv(crate::prefs::load().get("pick_color").and_then(|v| v.as_u64()).map_or(0xA8E0FF, |v| v as u32 & 0xFF_FFFF));
            self.st.picker = Some(Picker { hue, sat, val, fix: (id.to_string(), label.to_string()), drag: 0 });
            self.invalidate_all_dialog();
            return Vec::new();
        }
        let cmd = fixes::manual(id, arg.as_deref());
        let warn = fixes::confirm_text(id);
        if warn.is_none() && cmd.is_none() {
            return vec![Cmd::RunFix { id: id.to_string(), label: label.to_string(), arg }];
        }
        self.st.dialog = Some(Dialog {
            head: format!("{label}?"),
            body: warn.unwrap_or_else(|| fixes::what_happens(id)).to_string(),
            yes_label: Some("Да, давай".into()),
            no_label: "Отмена".into(),
            fix: Some((id.to_string(), label.to_string(), arg)),
            cmd,
        });
        self.invalidate_all_dialog();
        Vec::new()
    }

    /// Мышь в окне выбора цвета: `part` 1 — кольцо (оттенок по углу), 2 — квадрат (насыщенность по x, яркость по y).
    fn pick_at(&mut self, part: u8, x: i32, y: i32) {
        let g = self.st.pick_geo();
        let Some(p) = self.st.picker.as_mut() else { return };
        if part == 1 {
            let (dx, dy) = ((x - g.cx) as f32, (y - g.cy) as f32);
            if dx != 0.0 || dy != 0.0 {
                p.hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
            }
        } else {
            p.sat = ((x - g.square.x) as f32 / (g.square.w - 1).max(1) as f32).clamp(0.0, 1.0);
            p.val = 1.0 - ((y - g.square.y) as f32 / (g.square.h - 1).max(1) as f32).clamp(0.0, 1.0);
        }
        self.invalidate(g.win);
    }

    fn invalidate_all_dialog(&mut self) {
        let r = self.overlay_rect();
        self.invalidate(r);
        self.invalidate_right();
    }

    fn info_dialog(&mut self, head: &str, body: &str) {
        self.st.dialog = Some(Dialog { head: head.into(), body: body.into(), yes_label: None, no_label: "OK".into(), fix: None, cmd: None });
        self.invalidate_all_dialog();
    }

    fn activate(&mut self, h: Hit) -> Vec<Cmd> {
        self.log_action(h);
        let mut cmds = Vec::new();
        match h {
            Hit::TitleBtn(0) => cmds.push(Cmd::Minimize),
            Hit::TitleBtn(1) => cmds.push(Cmd::Maximize),
            Hit::TitleBtn(2) => cmds.push(Cmd::Quit),
            Hit::Tool(0) | Hit::Check => cmds.push(Cmd::RunChecks),
            Hit::Tool(i) if (1..=N_TABS as u8).contains(&i) => self.set_tab(i - 1),
            Hit::Tool(TOOL_LOG) => self.toggle_log(),
            Hit::Tab(i) => self.set_tab(i),
            Hit::Speed => cmds.push(Cmd::RunSpeed),
            Hit::CopyResume => {
                if let Some(s) = self.st.main_session().cloned() {
                    cmds.extend(self.copy_resume(&s));
                }
            }
            Hit::SessionCopy(i) => {
                if let Some(s) = self.st.sessions.get(i as usize).cloned() {
                    cmds.extend(self.copy_resume(&s));
                }
            }
            Hit::SessionOpen(i) => {
                if let Some(s) = self.st.sessions.get(i as usize).cloned() {
                    let c = crate::diag::resume_cmd(&s);
                    if c.is_empty() {
                        self.say(if s.id.is_empty() {
                            "Эта сессия только началась — продолжать пока нечего, она и так открыта."
                        } else {
                            "У этой сессии странный номер — не стану запускать его в терминале."
                        });
                        self.close_popup();
                        return cmds;
                    }
                    cmds.push(Cmd::OpenResume(c));
                    self.say("Открываю терминал с этой сессией, мур!");
                    self.close_popup();
                }
            }
            // раньше тут был «×»: он прятал и реплику, и кота до следующей проверки — владелица: «крестик там не нужен»
            Hit::BalloonMore => self.toggle_popup(Popup::Problems),
            Hit::Problem(i) => {
                let p = self.st.problems().into_iter().nth(i as usize);
                self.close_popup();
                if let Some((title, _, key)) = p {
                    // на вкладку этой проблемы; строки там идут от бед к порядку, так что она наверху
                    if let Some(t) = CATS.iter().position(|c| c.key() == key) {
                        self.set_tab(t as u8);
                    }
                    let found = self.st.checks.iter().chain(self.st.speed_rows()).find(|c| c.title == title).cloned();
                    if let Some(c) = found {
                        let msg = format!("{}: {}.{}", c.title, c.value, if c.detail.is_empty() { String::new() } else { format!(" {}", c.detail) });
                        self.say(&msg);
                    }
                }
            }
            Hit::FixItem(i, j) => {
                let f = self.st.rows.get(i as usize).and_then(|r| r.fixes.get(j as usize).cloned());
                // раскрывающийся пункт («… ▸») — не действие: рядом открывается его список; нажали ещё раз — закрывается
                if f.as_ref().is_some_and(|f| f.id == "more") {
                    let next = if self.st.popup == Popup::RowMore(i, j) { Popup::RowFixes(i) } else { Popup::RowMore(i, j) };
                    self.set_popup(next);
                    return cmds;
                }
                self.close_popup();
                if let Some(f) = f {
                    cmds.extend(self.open_fix(&f.id, &f.label, f.arg.clone()));
                }
            }
            Hit::Fix(i) => {
                if let Some(f) = self.st.rows.get(i as usize).and_then(|r| r.fixes.first().cloned()) {
                    if f.id == "menu" {
                        // кнопка-заголовок: под ней список остальных действий строки; списки этой строки уже
                        // открыты — нажатие на кнопку закрывает их все
                        if matches!(self.st.popup, Popup::RowFixes(b) | Popup::RowMore(b, _) if b == i) {
                            self.close_popup();
                        } else {
                            self.st.fix_anchor = self.hit_rect(Hit::Fix(i));
                            self.set_popup(Popup::RowFixes(i));
                        }
                    } else if f.id == "unit_toggle" {
                        // «Показатели»: включить/выключить без подтверждения, включённый — сразу проверить
                        if let Some(u) = f.arg.as_deref().and_then(catalog::find) {
                            let on = !unit_on(u.id);
                            crate::prefs::set_unit(u.id, on);
                            self.say(&format!(
                                "{} — {}.",
                                u.title,
                                if on {
                                    "снова проверяю"
                                } else {
                                    "больше не проверяю (с компьютером ничего не делал)"
                                }
                            ));
                            if on {
                                cmds.push(Cmd::Recheck);
                            }
                            self.rebuild_rows();
                            self.invalidate_right();
                        }
                    } else {
                        cmds.extend(self.open_fix(&f.id, &f.label, f.arg.clone()));
                    }
                }
            }
            Hit::IgnoreAll => {
                let probs = self.st.problem_titles();
                if !probs.is_empty() {
                    crate::prefs::set_ignored(&probs, true);
                    self.say(&format!("Не считаю бедой: {}. Кот не грустит. Перезапуск приложения или «Вернуть всё» — снова слежу.", probs.len()));
                } else {
                    let all: Vec<String> = self.st.ignored.iter().cloned().collect();
                    crate::prefs::set_ignored(&all, false);
                    self.say("Снова слежу за всем.");
                }
                cmds.push(Cmd::IgnoreChanged);
            }
            Hit::Ignore(i) => {
                if let Some(title) = self.st.rows.get(i as usize).map(|r| r.title.clone()) {
                    let on = !self.st.ignored.contains(&title);
                    crate::prefs::set_ignored(std::slice::from_ref(&title), on);
                    self.say(&if on {
                        format!("{title} — больше не считаю бедой, кот не грустит. Вернуть — «Не игнорировать».")
                    } else {
                        format!("{title} — снова слежу.")
                    });
                    cmds.push(Cmd::IgnoreChanged);
                }
            }
            Hit::Row(i) => {
                if let Some(r) = self.st.rows.get(i as usize) {
                    let msg = format!("{}: {}.{}", r.title, r.value, if r.detail.is_empty() { String::new() } else { format!(" {}", r.detail) });
                    self.say(&msg);
                }
            }
            Hit::MenuItem(m, i) => {
                let act = menus().get(m as usize).and_then(|x| x.1.get(i as usize).map(|y| y.1));
                self.close_popup();
                if let Some(a) = act {
                    cmds.extend(self.menu_act(a));
                }
            }
            Hit::PickRing | Hit::PickSquare => {}
            Hit::PickPreset(i) => {
                if let (Some(p), Some(c)) = (self.st.picker.as_mut(), PICK_PRESETS.get(i as usize)) {
                    (p.hue, p.sat, p.val) = rgb_hsv(*c);
                    let r = self.st.pick_geo().win;
                    self.invalidate(r);
                }
            }
            Hit::PickCancel => {
                self.st.picker = None;
                self.invalidate_all();
            }
            Hit::PickOk => {
                if let Some(p) = self.st.picker.take() {
                    let rgb = hsv_rgb(p.hue, p.sat, p.val);
                    crate::prefs::update(|v| v["pick_color"] = serde_json::json!(rgb));
                    self.invalidate_all();
                    cmds.push(Cmd::RunFix { id: p.fix.0, label: p.fix.1, arg: Some(format!("{rgb:06x}")) });
                }
            }
            Hit::DlgYes => {
                let d = self.st.dialog.take();
                self.invalidate_all_dialog();
                if let Some((id, label, arg)) = d.and_then(|d| d.fix) {
                    cmds.push(Cmd::RunFix { id, label, arg });
                }
            }
            Hit::DlgNo => {
                self.st.dialog = None;
                self.invalidate_all_dialog();
            }
            Hit::DlgCopy => {
                if let Some(c) = self.st.dialog.as_ref().and_then(|d| d.cmd.clone()) {
                    self.say(if cfg!(target_os = "macos") {
                        "Скопировал команду — вставь её в терминал (Cmd+V)."
                    } else if cfg!(windows) {
                        "Скопировал команду — вставь её в терминал (Ctrl+V)."
                    } else {
                        "Скопировал команду — вставь её в терминал (Ctrl+Shift+V)."
                    });
                    cmds.push(Cmd::CopyText(c));
                }
            }
            Hit::SpravkaSave => cmds.push(Cmd::SaveSpravka),
            Hit::SpravkaClose | Hit::SpravkaX => self.close_spravka(),
            _ => {}
        }
        cmds
    }

    fn copy_resume(&mut self, s: &Session) -> Vec<Cmd> {
        let cmd = crate::diag::resume_cmd(s);
        if cmd.is_empty() {
            self.say(if s.id.is_empty() {
                "Эта сессия только началась — у неё ещё нет номера."
            } else {
                "У этой сессии странный номер — копировать команду не стану."
            });
            return Vec::new();
        }
        self.say(&format!("Скопировал! Вставь в терминал: {cmd}"));
        self.log("Команда resume скопирована в буфер обмена.");
        vec![Cmd::CopyText(cmd)]
    }

    fn menu_act(&mut self, a: MenuAct) -> Vec<Cmd> {
        match a {
            MenuAct::TextMode => vec![Cmd::TextMode],
            MenuAct::Quit => vec![Cmd::Quit],
            MenuAct::CheckAll => vec![Cmd::RunChecks],
            MenuAct::Speed => vec![Cmd::RunSpeed],
            MenuAct::ToggleLog => {
                self.toggle_log();
                Vec::new()
            }
            MenuAct::Fix(i) => match fixes::GENERAL.get(i as usize) {
                Some((id, label)) => self.open_fix(id, label, None),
                None => Vec::new(),
            },
            MenuAct::Spravka => {
                self.open_spravka();
                Vec::new()
            }
            MenuAct::Analytics => self.open_analytics(),
            MenuAct::Tray => {
                let on = !crate::tray::enabled();
                crate::prefs::update(|v| v["tray"] = serde_json::json!(on));
                self.say(match (on, cfg!(target_os = "macos"), cfg!(windows)) {
                    (true, true, _) => "Значок с лимитами ИИ — в строке меню.",
                    (true, _, true) => "Значок с лимитами ИИ — в области уведомлений.",
                    (true, _, _) => "Значок с лимитами ИИ — в панели.",
                    (false, true, _) => "Значок с лимитами ИИ убран из строки меню.",
                    (false, _, true) => "Значок с лимитами ИИ убран из области уведомлений.",
                    (false, _, _) => "Значок с лимитами ИИ убран из панели.",
                });
                vec![Cmd::TrayChanged]
            }
            MenuAct::TrayNum(n) => {
                crate::tray::set_number_choice(n);
                Vec::new()
            }
            MenuAct::LimitsNotify => {
                crate::tray::set_notify(!crate::tray::notify_on());
                Vec::new()
            }
            MenuAct::TrayAgents(c) => {
                crate::tray::set_agents_choice(c);
                Vec::new()
            }
            MenuAct::TrayPic => {
                crate::tray::set_pic(!crate::tray::pic_on());
                Vec::new()
            }
            MenuAct::TrayAnim => {
                crate::tray::set_anim(!crate::tray::anim_pref());
                Vec::new()
            }
            MenuAct::TrayDots => {
                crate::tray::set_dots(!crate::tray::dots_on());
                Vec::new()
            }
            MenuAct::TrayBlack => {
                crate::tray::set_black(!crate::tray::black_on());
                Vec::new()
            }
            MenuAct::TrayWin(w) => {
                crate::tray::set_window_choice(w);
                Vec::new()
            }
            MenuAct::Sep => Vec::new(),
            MenuAct::WidgetShow => vec![Cmd::ShowWidget],
            MenuAct::WidgetStyle(i) => {
                let id = crate::widget_look::STYLES.get(i as usize).map_or("window", |s| s.id());
                crate::prefs::update(|v| v["widget_style"] = serde_json::json!(id));
                vec![Cmd::WidgetChanged]
            }
            MenuAct::WidgetSize(i) => {
                crate::prefs::update(|v| v["widget_size"] = serde_json::json!(if i == 0 { "small" } else { "medium" }));
                let (style, _) = crate::widget_look::chosen();
                if i == 1 && crate::widget_look::fit_size(style, crate::widget_look::Size::Medium) == crate::widget_look::Size::Small {
                    self.say("«Стекло» бывает только маленьким. Средний размер — у «Окна» и «Монитора».");
                }
                vec![Cmd::WidgetChanged]
            }
            MenuAct::Lang(i) => {
                // язык задан переменной окружения — выбор в меню ничего бы не изменил; скажем об этом, а не промолчим
                if std::env::var("APTECHKA_LANG").ok().as_deref().and_then(crate::i18n::Lang::from_id).is_some() {
                    let m = "Язык задан переменной APTECHKA_LANG — выбор в меню не действует, пока она установлена.";
                    self.log(m);
                    self.say(m);
                    return Vec::new();
                }
                crate::i18n::set(match i {
                    1 => Some(crate::i18n::Lang::Ru),
                    2 => Some(crate::i18n::Lang::En),
                    _ => None,
                });
                // открытая справка свёрстана на прежнем языке — закрываем, остальное перерисуется
                self.st.spravka = None;
                self.invalidate_all();
                vec![Cmd::LangChanged]
            }
            MenuAct::Freq(i) => {
                let id = FREQ_IDS[(i as usize).min(2)];
                crate::prefs::update(|v| v["check_freq"] = serde_json::json!(id));
                self.log(match i {
                    0 => "Проверяю реже — бережёт батарею и трафик.",
                    2 => "Проверяю чаще.",
                    _ => "Проверяю как обычно.",
                });
                Vec::new()
            }
            MenuAct::AppAnim => {
                let on = !crate::prefs::app_anim();
                crate::prefs::update(|v| v["app_anim"] = serde_json::json!(on));
                self.say(if on { ANIM_ON_APP } else { ANIM_OFF_APP });
                vec![Cmd::AnimChanged]
            }
            MenuAct::WidgetAnim => {
                let on = !crate::widget_look::anim_enabled();
                crate::prefs::update(|v| v["widget_anim"] = serde_json::json!(on));
                self.say(if on { ANIM_ON_WIDGET } else { ANIM_OFF_WIDGET });
                Vec::new()
            }
            MenuAct::CustomGuide => {
                match crate::licenses::open_guide() {
                    Ok((p, true)) => self.say(&format!("Открыл инструкцию: {}", p.display())),
                    Ok((p, false)) => self.say(&format!("Инструкция лежит здесь: {}", p.display())),
                    Err(e) => self.say(&format!("Не смог положить инструкцию: {e}")),
                }
                Vec::new()
            }
            MenuAct::Licenses => {
                match crate::licenses::open() {
                    Ok((dir, true)) => self.say(&format!("Открыл папку с лицензиями: {}", dir.display())),
                    Ok((dir, false)) => self.say(&format!("Лицензии лежат здесь: {}", dir.display())),
                    Err(e) => self.say(&format!("Не смог положить лицензии: {e}")),
                }
                Vec::new()
            }
            MenuAct::About => {
                self.info_dialog(
                    &format!("Аптечка {}", env!("CARGO_PKG_VERSION")),
                    "Диагностика компьютера с котом-доктором: сеть, VPN и прокси, ИИ-помощники с их лимитами и расходом токенов, диски, темы и система. Без учётных записей и слежки: найденное не уходит с компьютера. Лицензия Apache 2.0, github.com/UlyanaPerova/first-aid-cat. Текстовый режим: aptechka --diag",
                );
                Vec::new()
            }
        }
    }

    pub fn key_escape(&mut self) {
        if self.st.picker.is_some() {
            self.st.picker = None;
            self.invalidate_all();
        } else if self.st.dialog.is_some() {
            self.st.dialog = None;
            self.invalidate_all_dialog();
        } else if self.st.spravka.is_some() {
            self.close_spravka();
        } else {
            self.close_popup();
        }
    }

    pub fn key_enter(&mut self) -> Vec<Cmd> {
        if self.st.picker.is_some() {
            return self.activate(Hit::PickOk);
        }
        if self.st.dialog.is_some() {
            return self.activate(Hit::DlgYes);
        }
        if let (Popup::Menu(m), Some(Hit::MenuItem(hm, i))) = (self.st.popup, self.st.hover) {
            if hm == m {
                return self.activate(Hit::MenuItem(m, i));
            }
        }
        Vec::new()
    }

    /// Стрелки в открытом меню: вверх/вниз — пункт, влево/вправо — соседнее меню. true — обработано.
    pub fn key_menu(&mut self, dy: i32, dx: i32) -> bool {
        let Popup::Menu(m) = self.st.popup else { return false };
        let all = menus();
        let before = self.overlay_rect();
        if dx != 0 {
            let n = all.len() as i32;
            let next = ((m as i32 + dx) % n + n) % n;
            self.st.popup = Popup::Menu(next as u8);
            self.st.hover = Some(Hit::MenuItem(next as u8, 0));
        } else {
            let len = all.get(m as usize).map_or(0, |x| x.1.len()) as i32;
            if len == 0 {
                return true;
            }
            let cur = match self.st.hover {
                Some(Hit::MenuItem(hm, i)) if hm == m => i as i32,
                _ => {
                    if dy > 0 {
                        -1
                    } else {
                        len
                    }
                }
            };
            let list = &all[m as usize].1;
            let mut next = ((cur + dy) % len + len) % len;
            // черту стрелками перешагиваем (две черты подряд не ставим, так что хватает одного шага)
            if list.get(next as usize).is_some_and(|x| x.1 == MenuAct::Sep) {
                next = ((next + dy.signum()) % len + len) % len;
            }
            self.st.hover = Some(Hit::MenuItem(m, next as u8));
        }
        self.hover_since = None;
        self.hide_tip();
        let after = self.overlay_rect();
        self.invalidate(before);
        self.invalidate(after);
        let g = self.st.geo();
        self.invalidate(g.menubar);
        true
    }

    /// Alt+буква открывает меню с такой первой буквой (как в Python-версии). true — нажатие обработано.
    pub fn key_alt(&mut self, ch: char) -> bool {
        if self.st.dialog.is_some() || self.st.spravka.is_some() {
            return false;
        }
        // латинская раскладка: та же клавиша, что русская буква (Alt+A = Alt+Ф «Файл»)
        const LAT: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
        const CYR: &str = "йцукенгшщзхъфывапролджэячсмитьбю";
        let low = ch.to_lowercase().next().unwrap_or(ch);
        // по-русски меню начинаются с русских букв, по-английски — с латинских: та же клавиша в другой раскладке
        let en = crate::i18n::lang() == crate::i18n::Lang::En;
        let want = if en {
            CYR.chars().position(|c| c == low).and_then(|i| LAT.chars().nth(i)).unwrap_or(low)
        } else {
            LAT.chars().position(|c| c == low).and_then(|i| CYR.chars().nth(i)).unwrap_or(low)
        };
        let found = menus().iter().position(|(name, _)| crate::i18n::tr(name).chars().next().and_then(|c| c.to_lowercase().next()) == Some(want));
        match found {
            Some(i) => {
                self.hide_tip();
                let before = self.overlay_rect();
                self.st.popup = Popup::Menu(i as u8);
                // меню с клавиатуры — выбор с начала, а не с пункта, где он был в прошлый раз
                self.st.hover = None;
                let after = self.overlay_rect();
                self.invalidate(before);
                self.invalidate(after);
                // меню открыли с клавиатуры поверх другого списка (например, «Полечить») — его кнопку отпустить
                self.invalidate_popup_anchors();
                true
            }
            None => false,
        }
    }

    /// Стрелки, PageUp/PageDown, Home/End в справке (в строках; большие числа — до края).
    pub fn key_scroll(&mut self, lines: i32) {
        if self.st.spravka.is_some() {
            let cur = self.st.scroll[2];
            self.set_scroll(2, cur + lines * 40 * self.st.k);
        }
    }

    // ───── справка ─────

    fn open_spravka(&mut self) {
        self.hide_tip();
        self.close_popup();
        self.st.dialog = None;
        let all: Vec<Check> = self.all_checks().cloned().collect();
        let doc = spravka::build(&all, &self.st.sessions);
        let pw = self.st.sp_geo().view.w;
        let page = spravka::layout(&mut self.g.fonts, &doc, pw);
        let n = doc.number.clone();
        self.st.spravka = Some(SpravkaState { doc, page, analytics: None });
        self.st.scroll[2] = 0;
        self.log(&format!("Выдана справка № {n}."));
        self.invalidate_all();
    }

    /// Открыть «Медкарту расхода ИИ»: сразу лист «Считаю…», цифры — когда фон прочтёт журналы.
    pub fn open_analytics(&mut self) -> Vec<Cmd> {
        self.hide_tip();
        self.close_popup();
        self.st.dialog = None;
        let a = spravka::Analytics { now: now_secs(), ..Default::default() };
        let pw = self.st.sp_geo().view.w;
        let page = spravka::analytics_layout(&mut self.g.fonts, &a, pw);
        let doc = spravka::build(&[], &[]);
        self.st.spravka = Some(SpravkaState { doc, page, analytics: Some(a) });
        self.st.scroll[2] = 0;
        self.invalidate_all();
        vec![Cmd::LoadAnalytics]
    }

    /// Цифры для «Медкарты расхода» готовы (лист ещё открыт — разложить заново).
    pub fn analytics_ready(&mut self, a: spravka::Analytics) {
        let pw = self.st.sp_geo().view.w;
        let Some(sp) = self.st.spravka.as_mut() else { return };
        if sp.analytics.is_none() {
            return;
        }
        sp.page = spravka::analytics_layout(&mut self.g.fonts, &a, pw);
        sp.analytics = Some(a);
        self.invalidate_all();
    }

    fn close_spravka(&mut self) {
        if self.st.spravka.take().is_some() {
            self.invalidate_all();
        }
    }

    /// Справка картинкой для «Сохранить как картинку…»: (путь, ширина, высота, RGB). Лист рисуется
    /// в двойном размере, как в Python (page_surface(doc, 2)).
    pub fn spravka_png(&mut self) -> Option<(String, usize, usize, Vec<u8>)> {
        let sp = self.st.spravka.as_ref()?;
        // «Изображения» там, где они сейчас (на Windows — может быть в OneDrive), а не жёстко ~/Pictures
        let dir = crate::dupes::pictures_dir()?.to_string_lossy().into_owned();
        if let Some(a) = &sp.analytics {
            let t = localtime(a.now);
            let path = format!("{dir}/{}_{}-{:02}-{:02}.png", crate::i18n::pick("Расход_ИИ", "AI_usage"), t.year, t.mon, t.mday);
            let page = spravka::analytics_layout(&mut self.g.fonts, a, spravka::W * 2);
            let (w, h, rgb) = spravka::page_rgb(&mut self.g.fonts, &page);
            return Some((path, w, h, rgb));
        }
        let path = format!("{dir}/{}_{}.png", crate::i18n::pick("Справка", "Medical_note"), sp.doc.number);
        let (w, h, rgb) = spravka::render_rgb(&mut self.g.fonts, &sp.doc, spravka::W * 2);
        Some((path, w, h, rgb))
    }

    // ───── подсказки ─────

    // ───── специальные возможности (экранный диктор, управление программой со стороны: AT-SPI / UIA / NSAccessibility)

    /// Всё, на что можно нажать, и главный текст — для дерева специальных возможностей (main.rs, a11y).
    /// id у элемента постоянный, пока он на месте (по виду элемента и номеру), чтобы диктор не терял фокус.
    pub fn a11y_nodes(&mut self) -> Vec<A11yNode> {
        self.ensure_hits();
        let mut out = Vec::new();
        let hits = self.hits.clone();
        for (r, h) in hits {
            let Some((role, name)) = self.a11y_label(h) else { continue };
            let selected = matches!(h, Hit::Tab(i) if i == self.st.tab);
            out.push(A11yNode { id: a11y_id(h), role, name, rect: r, selected, value: String::new() });
        }
        // облачко кота (что сейчас происходит) — текстом
        let g = self.st.geo();
        if !self.st.balloon.is_empty() {
            out.push(A11yNode {
                id: 1,
                role: A11yRole::Label,
                name: self.st.balloon.clone(),
                rect: g.balloon,
                selected: false,
                value: String::new(),
            });
        }
        out
    }

    /// Нажать элемент по id (действие «нажать» от диктора или со стороны): как щелчок мышью в его середину.
    pub fn a11y_click(&mut self, id: u64) -> Vec<Cmd> {
        self.ensure_hits();
        let Some((r, _)) = self.hits.iter().rev().find(|(_, h)| a11y_id(*h) == id).cloned() else { return Vec::new() };
        let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
        let mut cmds = self.mouse_down(x, y);
        cmds.extend(self.mouse_up(x, y));
        cmds
    }

    /// Роль и название элемента по-русски (то, что прочтёт диктор). None — не показывать (служебное).
    fn a11y_label(&self, h: Hit) -> Option<(A11yRole, String)> {
        let row = |i: u16| self.st.rows.get(i as usize);
        let status_word = |s: &str| match s {
            "ok" => "в порядке",
            "warn" => "внимание",
            "bad" => "беда",
            "checking" => "проверяю",
            "off" => "выключено",
            _ => "для сведения",
        };
        let menus = menus();
        // составные надписи переводим по частям (i18n.rs): склеенную целиком фразу в таблице не найти
        let tr = crate::i18n::t;
        Some(match h {
            Hit::TitleDrag | Hit::Split | Hit::Block | Hit::Dismiss | Hit::Thumb(_) | Hit::Track(_) | Hit::Status(_) => return None,
            Hit::ScrollUp(_) => (A11yRole::Button, "Прокрутить вверх".into()),
            Hit::ScrollDown(_) => (A11yRole::Button, "Прокрутить вниз".into()),
            Hit::Menu(i) => (A11yRole::MenuItem, menus.get(i as usize).map(|m| m.0.to_string())?),
            Hit::MenuItem(m, i) => (A11yRole::MenuItem, menus.get(m as usize)?.1.get(i as usize)?.0.clone()),
            Hit::Tab(i) => (A11yRole::Tab, tab_name(i as usize).to_string()),
            Hit::SessionsBtn => (A11yRole::Button, "Сессии ИИ-помощников".into()),
            Hit::SessionCopy(i) => {
                let s = self.st.sessions.get(i as usize)?;
                (A11yRole::Button, format!("Скопировать команду продолжения: {}", if s.title.is_empty() { &s.cwd } else { &s.title }))
            }
            Hit::SessionOpen(i) => {
                let s = self.st.sessions.get(i as usize)?;
                (A11yRole::Button, format!("Открыть сессию: {}", if s.title.is_empty() { &s.cwd } else { &s.title }))
            }
            Hit::Fix(i) => {
                let r = row(i)?;
                (A11yRole::Button, format!("{} — {}", tr(&r.fixes.first()?.label), tr(&r.title)))
            }
            Hit::IgnoreAll => (A11yRole::Button, self.st.ignore_all_label()?.to_string()),
            Hit::Ignore(i) => {
                let r = row(i)?;
                let l = if self.st.ignored.contains(&r.title) { "Не игнорировать" } else { "Игнорировать" };
                (A11yRole::Button, format!("{} — {}", tr(l), tr(&r.title)))
            }
            Hit::Row(i) => {
                let r = row(i)?;
                let mut t = format!("{}: {}, {}", tr(&r.title), tr(status_word(&r.status)), tr(&r.value));
                if !r.detail.is_empty() {
                    t.push_str(". ");
                    t.push_str(&tr(&r.detail));
                }
                (A11yRole::Row, t)
            }
            Hit::Art => (A11yRole::Button, "Кот-доктор (погладить)".into()),
            Hit::PickOk => (A11yRole::Button, "ОК".into()),
            Hit::PickCancel => (A11yRole::Button, "Отмена".into()),
            Hit::DlgYes => (A11yRole::Button, self.st.dialog.as_ref()?.yes_label.clone().unwrap_or_else(|| "Да".into())),
            Hit::DlgNo => (A11yRole::Button, self.st.dialog.as_ref()?.no_label.clone()),
            Hit::DlgCopy => (A11yRole::Button, "Скопировать команду".into()),
            Hit::SpravkaSave => (A11yRole::Button, "Сохранить справку".into()),
            Hit::SpravkaClose | Hit::SpravkaX => (A11yRole::Button, "Закрыть справку".into()),
            Hit::Speed => {
                let v: Vec<String> = self.st.speed_checks.iter().map(|c| format!("{} {}", tr(&c.title), tr(&c.value))).collect();
                (
                    A11yRole::Button,
                    if v.is_empty() {
                        "Измерить скорость интернета".into()
                    } else {
                        format!("Скорость интернета: {}. Измерить заново", v.join(", "))
                    },
                )
            }
            other => (A11yRole::Button, self.tip_text(other)?),
        })
    }

    fn tip_text(&self, h: Hit) -> Option<String> {
        // подсказка кнопки: «Проверить всё», вкладки (из каталога этой системы), журнал, лечение
        let tool_tip = |i: u8| -> Option<&'static str> {
            let i = i as usize;
            Some(match i {
                0 => "Проверить всё",
                _ if i == TOOL_LOG as usize => "Журнал проверок",
                _ if i == TOOL_HEAL as usize => "Полечить…",
                _ if i == N_TABS => "Показатели: что проверять",
                _ if i > N_TABS => return None,
                _ => match CATS[i - 1] {
                    catalog::Cat::Net => "Сеть и VPN",
                    catalog::Cat::Ai => "ИИ-помощники",
                    cat => cat.name(),
                },
            })
        };
        let row = |i: u16| self.st.rows.get(i as usize);
        match h {
            Hit::Tool(i) => tool_tip(i).map(|t| t.to_string()),
            Hit::Tab(i) => Some(tab_name(i as usize).to_string()),
            Hit::Split => Some("Потяните, чтобы поменять высоту таблицы и журнала".into()),
            Hit::Status(0) => Some("Система".into()),
            Hit::Status(1) => Some("Сетевой интерфейс".into()),
            Hit::Status(2) => Some("Время сейчас".into()),
            Hit::Status(_) => Some("Время последней проверки".into()),
            Hit::TitleBtn(0) => Some("Свернуть".into()),
            Hit::TitleBtn(1) => Some(if self.st.maxed { "Восстановить" } else { "Развернуть" }.into()),
            Hit::TitleBtn(2) => Some("Закрыть".into()),
            Hit::Check => Some("Проверить всё заново".into()),
            Hit::Speed => Some("Скорость интернета. Нажми, чтобы измерить заново".into()),
            Hit::CopyResume => Some("Скопировать команду, чтобы продолжить эту сессию".into()),
            Hit::BalloonMore => Some("Список проблем".into()),
            Hit::Problem(_) => None,
            Hit::FixItem(..) => None,
            Hit::Fix(i) => row(i).and_then(|r| r.fixes.first()).map(|f| f.label.clone()),
            Hit::IgnoreAll => Some(if self.st.problem_titles().is_empty() {
                "Снова считать бедой всё, что игнорируется".into()
            } else {
                "Не считать бедой ни одну из нынешних проблем (до перезапуска приложения)".into()
            }),
            Hit::Ignore(i) => row(i).map(|r| {
                if self.st.ignored.contains(&r.title) {
                    "Снова считать это бедой".into()
                } else {
                    "Игнорировать: не считать это бедой (кот не будет грустить)".into()
                }
            }),
            Hit::Row(i) => row(i).filter(|r| !r.detail.is_empty()).map(|r| r.detail.clone()),
            _ => None,
        }
    }

    fn hide_tip(&mut self) {
        if self.st.tip.is_some() {
            let before = self.overlay_rect();
            self.st.tip = None;
            self.invalidate(before);
        }
    }

    fn show_tip(&mut self, text: String) {
        self.st.tip = Some(Tip { text, x: self.mouse.0, y: self.mouse.1 });
        let r = self.overlay_rect();
        self.invalidate(r);
    }

    /// Раз в кадр: пора ли показать подсказку под неподвижной мышью.
    pub fn tick_tip(&mut self) {
        // реплика на тычок висит 4 с, потом в облачке снова прежнее сообщение
        // (если за это время туда не написали что-то новое)
        if let Some((t0, _, _)) = &self.quip {
            if t0.elapsed() >= QUIP_TIME {
                let (_, prev, shown) = self.quip.take().unwrap();
                if self.st.balloon == shown {
                    self.say(&prev);
                }
            }
        }
        if let Some((_, t0)) = self.st.tab_anim {
            let r = self.st.geo().tabs;
            self.invalidate(r);
            if t0.elapsed() >= TAB_ANIM {
                self.st.tab_anim = None;
            }
        }
        let Some(t0) = self.hover_since else { return };
        if self.st.tip.is_some() || t0.elapsed() < TIP_DELAY {
            return;
        }
        if self.st.popup != Popup::None || self.st.dialog.is_some() || self.st.spravka.is_some() || self.st.drag.is_some() {
            return;
        }
        // мышь ещё над тем же (окно могли сдвинуть или развернуть без её движения)
        self.ensure_hits();
        if self.st.hover.is_some() && self.hit_at(self.mouse.0, self.mouse.1) != self.st.hover {
            self.hover_since = None;
            return;
        }
        if let Some(text) = self.st.hover.and_then(|h| self.tip_text(h)) {
            self.show_tip(text);
        }
    }

    /// Для проверки без окна: сценарий действий (UI_DO).
    pub fn script(&mut self, what: &str) -> Vec<Cmd> {
        self.ensure_hits();
        let mut cmds = Vec::new();
        // fix<N> — кнопка починки строки N, ign<N> — её «Игнорировать»
        if let Some(h) = what
            .strip_prefix("fix")
            .map(|n| Hit::Fix(n.parse().unwrap_or(0)))
            .or_else(|| what.strip_prefix("ign").map(|n| Hit::Ignore(n.parse().unwrap_or(0))))
        {
            if self.hits.iter().any(|(_, x)| *x == h) {
                cmds.extend(self.activate(h));
            }
        } else if let Some(n) = what.strip_prefix("tab") {
            self.set_tab(n.parse().unwrap_or(0));
            self.st.tab_anim = None; // для снимка — сразу конечное положение
        } else if let Some(n) = what.strip_prefix("tip") {
            // tip<tool3|fix0|row1|check|speed|copy|bclose> — навести мышь и сразу показать подсказку
            let hit = match n {
                "check" => Some(Hit::Check),
                "speed" => Some(Hit::Speed),
                "copy" => Some(Hit::CopyResume),
                "bmore" => Some(Hit::BalloonMore),
                _ => n
                    .strip_prefix("tool")
                    .and_then(|v| v.parse().ok())
                    .map(Hit::Tool)
                    .or_else(|| n.strip_prefix("fix").and_then(|v| v.parse().ok()).map(Hit::Fix))
                    .or_else(|| n.strip_prefix("ign").and_then(|v| v.parse().ok()).map(Hit::Ignore))
                    .or_else(|| n.strip_prefix("row").and_then(|v| v.parse().ok()).map(Hit::Row)),
            };
            if let Some(h) = hit {
                let r = self.hit_rect(h);
                self.mouse = (r.x + r.w / 2, r.y + r.h / 2);
                self.st.hover = Some(h);
                if let Some(t) = self.tip_text(h) {
                    self.show_tip(t);
                }
            }
        } else if let Some(t) = what.strip_prefix("menu:") {
            // menu:<часть названия строки> — нажать кнопку этой строки настоящим нажатием мыши (у строки со списком
            // действий откроется список)
            if let Some(i) = self.st.rows.iter().position(|r| r.title.contains(t)) {
                // строка может быть ниже видимой части таблицы — подкрутить её в поле зрения, как это сделал бы человек
                if self.hit_rect(Hit::Fix(i as u16)).is_empty() {
                    let rh = 26 * self.st.k;
                    self.set_scroll(0, (i as i32 - 3).max(0) * rh);
                    self.hits_ok = false;
                    self.ensure_hits();
                }
                let r = self.hit_rect(Hit::Fix(i as u16));
                if !r.is_empty() {
                    let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
                    self.mouse_move(x, y);
                    cmds.extend(self.mouse_down(x, y));
                    cmds.extend(self.mouse_up(x, y));
                }
            }
        } else if let Some(t) = what.strip_prefix("item:") {
            // item:<часть подписи> — нажать мышью пункт открытого списка действий строки; мышь остаётся на пункте
            let row = match self.st.popup {
                Popup::RowFixes(i) | Popup::RowMore(i, _) => Some(i),
                _ => None,
            };
            let item = row.and_then(|i| {
                self.st.rows.get(i as usize)?.fixes.iter().position(|f| f.id != "menu" && f.label.contains(t)).map(|j| Hit::FixItem(i, j as u16))
            });
            if let Some(h) = item {
                self.hits_ok = false;
                self.ensure_hits();
                let r = self.hit_rect(h);
                if !r.is_empty() {
                    let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
                    self.mouse_move(x, y);
                    cmds.extend(self.mouse_down(x, y));
                    cmds.extend(self.mouse_up(x, y));
                    self.mouse_move(x, y);
                }
            }
        } else if let Some(id) = what.strip_prefix("runfix:") {
            // runfix:<id> — как нажатие кнопки лечения (для проверки в DRY_RUN); yes — «Да, давай» в окне вопроса
            cmds.extend(self.open_fix(id, id, None));
        } else if what == "yes" {
            cmds.extend(self.activate(Hit::DlgYes));
        } else if what == "spravka" {
            self.open_spravka();
        } else if what == "analytics" {
            // в снимке — сразу с цифрами (читаем журналы здесь же)
            let _ = self.open_analytics();
            self.analytics_ready(spravka::Analytics::load());
        } else if let Some(n) = what.strip_prefix("spscroll") {
            // spscroll<N> — прокрутить справку на N логических пикселей
            let d: i32 = n.parse().unwrap_or(0);
            let cur = self.st.scroll[2];
            self.set_scroll(2, cur + d * self.st.k);
        } else if let Some(c) = what.strip_prefix("alt:").and_then(|t| t.chars().next()) {
            self.key_alt(c);
        } else if let Some(n) = what.strip_prefix("menu") {
            self.st.popup = Popup::Menu(n.parse().unwrap_or(0));
        } else if what == "sessions" {
            self.st.popup = Popup::Sessions;
        } else if what == "heal" {
            self.st.popup = Popup::Heal;
        } else if what == "problems" {
            self.st.popup = Popup::Problems;
        } else if let Some(n) = what.strip_prefix("lang") {
            // lang<0|1|2> — как пункт меню «Вид → Язык» (смена языка при уже показанных проверках)
            cmds.extend(self.menu_act(MenuAct::Lang(n.parse().unwrap_or(0))));
        } else if what == "about" {
            cmds.extend(self.menu_act(MenuAct::About));
        } else if let Some(n) = what.strip_prefix("hover") {
            // hover:<id> — подсветить строку таблицы
            let i: u16 = n.parse().unwrap_or(0);
            self.st.hover = Some(Hit::Row(i));
        }
        self.invalidate_all();
        cmds
    }
}

pub const OK_CLAUDE_ON: [&str; 2] = ["Сеть в порядке, Клод на связи. Мур~", "Клод думает рядом, а я сторожу сеть."];
pub const OK_CLAUDE_OFF: [&str; 2] =
    ["Сеть в порядке. Клод сейчас отдыхает, но до него можно дозвониться.", "Всё хорошо. Клод выключен — открой терминал, если без него скучно."];
const OK_PHRASES: [&str; 5] = [
    "Всё хорошо, мур! Можно спокойно работать.",
    "Пульс ровный, сеть дышит. Я рядом!",
    "Проверил всё-всё. Хорошо, что ты заглядываешь :3",
    "Всё здорово! Не забудь попить водички.",
    "Сеть в порядке. Мур~",
];

const QUIP_TIME: Duration = Duration::from_secs(4);

/// Случайная фраза «всё хорошо» с учётом того, запущен ли Клод на самом деле.
fn ok_phrase(live: bool) -> String {
    let pool: Vec<&str> = OK_PHRASES.iter().chain(if live { OK_CLAUDE_ON.iter() } else { OK_CLAUDE_OFF.iter() }).copied().collect();
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) as usize;
    pool.get(n % pool.len().max(1)).copied().unwrap_or("Мур~").to_string()
}

/// Подпись системы для строки состояния: «Linux 7.0.0», «Windows 11 (26100)», «macOS 15.1».
fn os_label() -> String {
    if cfg!(target_os = "linux") {
        let k = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        format!("Linux {}", k.trim().split('-').next().unwrap_or(""))
    } else if cfg!(windows) {
        // номер сборки из «cmd /c ver»: «Microsoft Windows [Version 10.0.26100.1742]»
        let (_, v) = crate::diag::run(&["cmd", "/c", "ver"], 5);
        let build: u32 = v.split('.').nth(2).and_then(|b| b.trim_end_matches(']').parse().ok()).unwrap_or(0);
        if build >= 22000 {
            format!("Windows 11 ({build})")
        } else if build > 0 {
            format!("Windows 10 ({build})")
        } else {
            "Windows".into()
        }
    } else if cfg!(target_os = "macos") {
        format!("macOS {}", crate::diag::run(&["sw_vers", "-productVersion"], 5).1.trim())
    } else {
        String::new()
    }
}

/// Части третьей ячейки строки состояния: система, сетевой интерфейс (если известен), часы.
fn status3_parts(os: &str, iface: &str, hms: (i32, i32, i32)) -> Vec<(u8, String)> {
    let mut v = Vec::new();
    if !os.is_empty() {
        v.push((0, os.to_string()));
    }
    if !iface.is_empty() {
        v.push((1, iface.to_string()));
    }
    v.push((2, format!("{:02}:{:02}:{:02}", hms.0, hms.1, hms.2)));
    v
}

fn default_iface() -> String {
    // интерфейс маршрута по умолчанию из /proc/net/route
    std::fs::read_to_string("/proc/net/route")
        .ok()
        .and_then(|t| {
            t.lines().skip(1).find_map(|l| {
                let mut f = l.split_whitespace();
                let iface = f.next()?;
                (f.next()? == "00000000").then(|| iface.to_string())
            })
        })
        // macOS и Windows: интерфейс, через который система идёт в интернет
        .or_else(|| crate::netproxy::route_iface(crate::netproxy::local_ip().as_deref()))
        .unwrap_or_default()
}

// ───────────────────────────── Рисование ─────────────────────────────

struct P<'a, 'b> {
    c: &'a mut Canvas<'b>,
    g: &'a mut Gfx,
    s: &'a St,
    geo: Geo,
    hits: Option<&'a mut Vec<(Rect, Hit)>>,
}

impl P<'_, '_> {
    fn u(&self, n: i32) -> i32 {
        n * self.s.k
    }
    fn fs(&self, n: i32) -> u16 {
        (n * self.s.k) as u16
    }
    fn painting(&self, r: Rect) -> bool {
        !self.c.clip.intersect(r).is_empty()
    }
    fn hit(&mut self, r: Rect, h: Hit) {
        if let Some(v) = self.hits.as_mut() {
            if !r.is_empty() {
                v.push((r, h));
            }
        }
    }
    fn hover(&self, h: Hit) -> bool {
        self.s.hover == Some(h)
    }
    fn down(&self, h: Hit) -> bool {
        self.s.hover == Some(h) && self.s.pressed == Some(h)
    }
    fn text(&mut self, x: i32, base: i32, s: &str, col: u32, px: u16, bold: bool) {
        self.g.fonts.draw(self.c, x, base, s, col, px, bold);
    }
    /// Строка слева в полосе r (по вертикали по центру).
    fn text_l(&mut self, r: Rect, pad: i32, s: &str, col: u32, px: u16, bold: bool) {
        let base = self.g.fonts.center_base(r.y, r.h, px);
        self.text(r.x + pad, base, s, col, px, bold);
    }
    fn text_c(&mut self, r: Rect, s: &str, col: u32, px: u16, bold: bool) {
        let w = self.g.fonts.width(s, px, bold);
        let base = self.g.fonts.center_base(r.y, r.h, px);
        self.text(r.x + (r.w - w) / 2, base, s, col, px, bold);
    }
    fn width(&mut self, s: &str, px: u16, bold: bool) -> i32 {
        self.g.fonts.width(s, px, bold)
    }
    fn icon(&mut self, name: &'static str, x: i32, y: i32, size: i32) {
        if let Some(pm) = self.g.icons.get(name, size as u32) {
            self.c.blit(pm, x, y);
        }
    }
    fn status_icon(&mut self, st: &str, x: i32, y: i32, size: i32, lamp: bool) {
        if let Some(pm) = self.g.icons.status(st, size as u32, lamp) {
            self.c.blit(pm, x, y);
        }
    }

    /// Кнопка XP с подписью. Возвращает true, если нажата.
    fn button(&mut self, r: Rect, label: &str, h: Hit, enabled: bool, default: bool) {
        if enabled {
            self.hit(r, h);
        }
        let down = enabled && self.down(h);
        let mut face = FACE;
        if enabled && self.hover(h) && !down {
            face = 0xDCD8D0;
        }
        let rr = if default { r.inset(1) } else { r };
        if default {
            self.c.fill(r, BLACK);
        }
        if down {
            self.c.pressed(rr, 0xC8C4BC)
        } else {
            self.c.raised(rr, face)
        }
        let px = self.fs(13);
        let shift = if down { self.s.k } else { 0 };
        let col = if enabled { BLACK } else { SHADOW };
        let tr = Rect::new(rr.x + shift, rr.y + shift, rr.w, rr.h);
        if !enabled {
            let w1 = Rect::new(tr.x + 1, tr.y + 1, tr.w, tr.h);
            self.text_c(w1, label, WHITE, px, false);
        }
        self.text_c(tr, label, col, px, false);
    }

    fn base(&mut self) {
        let g = self.geo.clone();
        let whole = Rect::new(0, 0, self.s.w, self.s.h);
        self.c.fill(whole, FACE);
        self.titlebar(&g);
        self.menubar(&g);
        self.toolbar(&g);
        self.artframe(&g);
        self.claude(&g);
        self.balloon(&g);
        self.tabs(&g);
        self.speed(&g);
        self.table(&g);
        self.log(&g);
        self.statusbar(&g);
        self.size_grip();
    }

    // ── заголовок окна ──
    fn titlebar(&mut self, g: &Geo) {
        let t = g.title;
        self.hit(t, Hit::TitleDrag);
        if !self.painting(t) {
            self.btns(g);
            return;
        }
        self.c.gradient_h(t, &[(0.0, 0x001C9E), (0.35, 0x0039C2), (0.7, 0x0056E6), (1.0, 0x046AFA)]);
        self.c.hline(t.x, t.bottom() - 1, t.w, 0x00238F);
        self.icon("heal", self.u(6), (t.h - self.u(18)) / 2, self.u(18));
        let px = self.fs(15);
        let base = self.g.fonts.center_base(t.y, t.h, px);
        self.text(self.u(30), base + 1, "Аптечка", 0x001060, px, true);
        self.text(self.u(30), base, "Аптечка", WHITE, px, true);
        self.btns(g);
    }

    fn btns(&mut self, g: &Geo) {
        let t = g.title;
        let sz = self.u(22);
        for i in 0..3u8 {
            let r = Rect::new(t.right() - self.u(6) - (3 - i as i32) * (sz + self.u(2)), (t.h - sz) / 2, sz, sz);
            let enabled = true;
            if enabled {
                self.hit(r, Hit::TitleBtn(i));
            }
            if !self.painting(r) {
                continue;
            }
            if enabled && self.down(Hit::TitleBtn(i)) {
                self.c.pressed(r, FACE)
            } else {
                self.c.raised(r, FACE)
            }
            let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
            let col = if enabled { BLACK } else { SHADOW };
            let k = self.s.k;
            match i {
                0 => self.c.fill(Rect::new(cx - 4 * k, cy + 3 * k, 8 * k, 2 * k), col),
                1 if self.s.maxed => {
                    // «восстановить»: два окошка, заднее выглядывает справа сверху
                    self.c.bevel(Rect::new(cx - 2 * k, cy - 5 * k, 8 * k, 6 * k), col, col);
                    self.c.fill(Rect::new(cx - 2 * k, cy - 5 * k, 8 * k, 2 * k), col);
                    self.c.fill(Rect::new(cx - 5 * k, cy - 2 * k, 8 * k, 7 * k), FACE);
                    self.c.bevel(Rect::new(cx - 5 * k, cy - 2 * k, 8 * k, 7 * k), col, col);
                    self.c.fill(Rect::new(cx - 5 * k, cy - 2 * k, 8 * k, 2 * k), col);
                }
                1 => {
                    // как в Python-версии: рамка и толстый верх
                    self.c.bevel(Rect::new(cx - 6 * k, cy - 5 * k, 12 * k, 10 * k), col, col);
                    self.c.fill(Rect::new(cx - 6 * k, cy - 5 * k, 12 * k, 2 * k), col);
                }
                _ => {
                    for d in -4 * k..=4 * k {
                        for w in 0..(k.max(1) + 1) {
                            self.c.put(cx + d + w, cy + d, col);
                            self.c.put(cx + d + w, cy - d, col);
                        }
                    }
                }
            }
        }
    }

    // ── меню ──
    fn menu_rects(&mut self) -> Vec<Rect> {
        let px = self.fs(15);
        let mut x = self.u(4);
        let mut out = Vec::new();
        let bar = self.geo.menubar;
        for (name, _) in menus() {
            let w = self.g.fonts.width(name, px, false) + self.u(24);
            out.push(Rect::new(x, bar.y + self.u(2), w, bar.h - self.u(3)));
            x += w + self.u(2);
        }
        out
    }

    fn menubar(&mut self, g: &Geo) {
        let bar = g.menubar;
        self.c.hline(bar.x, bar.bottom() - 1, bar.w, WHITE);
        let px = self.fs(15);
        for (i, (name, _)) in menus().into_iter().enumerate() {
            let r = self.menu_rects().get(i).copied().unwrap_or_default();
            self.hit(r, Hit::Menu(i as u8));
            if !self.painting(r) {
                continue;
            }
            let open = self.s.popup == Popup::Menu(i as u8);
            if open {
                self.c.bevel(r, SHADOW, WHITE);
            } else if self.hover(Hit::Menu(i as u8)) {
                self.c.bevel(r, WHITE, SHADOW);
            }
            let w = self.width(name, px, false);
            let base = self.g.fonts.center_base(r.y, r.h, px);
            let x = r.x + (r.w - w) / 2;
            self.text(x, base, name, BLACK, px, false);
            // подчёркнута первая буква (как в Python-версии)
            let first = name.chars().next().map(|c| c.to_string()).unwrap_or_default();
            let fw = self.width(&first, px, false);
            self.c.hline(x, base + self.u(2), fw, BLACK);
        }
    }

    // ── панель инструментов ──
    fn toolbar(&mut self, g: &Geo) {
        for (i, name) in TOOL_ICONS.iter().enumerate() {
            let r = g.tools[i];
            let h = Hit::Tool(i as u8);
            self.hit(r, h);
            if !self.painting(r) {
                continue;
            }
            // как в Python-версии: «залипает» только кнопка журнала (вкл/выкл)
            let active = i == TOOL_LOG as usize && self.s.log_vis;
            let down = self.down(h) || (i == TOOL_HEAL as usize && self.s.popup == Popup::Heal) || active;
            let face = if self.hover(h) && !down { 0xDCD8D0 } else { FACE };
            if down {
                self.c.pressed(r, if active { 0xCBC8C0 } else { 0xC8C4BC })
            } else {
                self.c.raised(r, face)
            }
            let sz = self.u(32);
            let off = if down { self.s.k } else { 0 };
            self.icon(name, r.x + (r.w - sz) / 2 + off, r.y + (r.h - sz) / 2 + off, sz);
        }
    }

    fn artframe(&mut self, g: &Geo) {
        self.hit(g.art, Hit::Art);
        if self.painting(g.frame) {
            self.c.sunken(g.frame, BLACK);
        }
    }

    // ── Claude ──
    fn group_box(&mut self, r: Rect, title: &str) {
        let top = r.y + self.u(8);
        let b = Rect::new(r.x, top, r.w, r.h - self.u(8));
        self.c.bevel(b, SHADOW, WHITE);
        self.c.bevel(Rect::new(b.x + 1, b.y + 1, b.w, b.h), WHITE, SHADOW);
        let px = self.fs(13);
        let w = self.width(title, px, false) + self.u(8);
        self.c.fill(Rect::new(r.x + self.u(8), r.y, w, self.u(16)), FACE);
        self.text(r.x + self.u(12), r.y + self.u(13), title, BLACK, px, false);
    }

    fn claude(&mut self, g: &Geo) {
        let r = g.claude;
        if !self.painting(r) {
            self.claude_hits(g);
            return;
        }
        self.group_box(r, "ИИ-агенты в терминале");
        let live: Vec<&Session> = self.s.sessions.iter().filter(|s| s.live).collect();
        let (lbl, sub, led) = if !live.is_empty() {
            let busy = live.iter().filter(|s| s.status == "busy").count();
            // кто включён: «Claude», «Claude, Codex»…
            let mut who: Vec<&str> = Vec::new();
            for s in &live {
                let n = crate::diag::agent_name(s.agent);
                if !who.contains(&n) {
                    who.push(n);
                }
            }
            (
                format!("{} · {} в терминале · {}", who.join(", "), live.len(), if busy > 0 { "думает" } else { "ждёт тебя" }),
                format!("Сессия: {} {}", crate::diag::agent_name(live[0].agent), live[0].id),
                "ok",
            )
        } else if let Some(s) = self.s.sessions.first() {
            ("Агенты выключены".to_string(), format!("Последняя: {} {}", crate::diag::agent_name(s.agent), s.id), "bad")
        } else {
            ("Агенты выключены".to_string(), "сессий пока нет".to_string(), "bad")
        };
        self.status_icon(led, r.x + self.u(10), r.y + self.u(28), self.u(16), true);
        let (copy_r, sess_r) = self.claude_btn_rects(g);
        let tx = r.x + self.u(34);
        let maxw = copy_r.x - tx - self.u(8);
        let px = self.fs(13);
        let l1 = self.g.fonts.fit(&lbl, maxw, px, false);
        let l2 = self.g.fonts.fit(&sub, maxw, px, false);
        self.text(tx, r.y + self.u(32), &l1, BLACK, px, false);
        self.text(tx, r.y + self.u(50), &l2, BLACK, px, false);
        let have = self.s.main_session().is_some();
        self.button(copy_r, "Копировать resume", Hit::CopyResume, have, false);
        self.button(sess_r, "Сессии", Hit::SessionsBtn, true, false);
        let ax = sess_r.right() - self.u(15);
        self.c.arrow(ax, sess_r.y + sess_r.h / 2, self.u(4), 1, BLACK);
    }

    fn claude_btn_rects(&mut self, g: &Geo) -> (Rect, Rect) {
        let r = g.claude;
        let px = self.fs(13);
        let h = self.u(24);
        let y = r.y + self.u(26);
        let w2 = self.width("Сессии", px, false) + self.u(46);
        let w1 = self.width("Копировать resume", px, false) + self.u(24);
        let sess = Rect::new(r.right() - self.u(8) - w2, y, w2, h);
        let copy = Rect::new(sess.x - self.u(6) - w1, y, w1, h);
        (copy, sess)
    }

    fn claude_hits(&mut self, g: &Geo) {
        let (c, s) = self.claude_btn_rects(g);
        if self.s.main_session().is_some() {
            self.hit(c, Hit::CopyResume);
        }
        self.hit(s, Hit::SessionsBtn);
    }

    // ── облачко ──
    fn balloon(&mut self, g: &Geo) {
        let r = g.balloon;
        if r.is_empty() {
            return;
        }
        let av = self.u(52);
        if self.painting(r) {
            if let Some(pm) = self.s.avatar.as_ref() {
                self.c.blit(pm, r.x, r.y + (r.h - av) / 2);
            }
        }
        let b = Rect::new(r.x + av + self.u(8), r.y, r.w - av - self.u(8), r.h);
        let close = self.balloon_more_rect(g);
        self.hit(close, Hit::BalloonMore);
        if !self.painting(r) {
            return;
        }
        self.c.fill(b, TIP);
        self.c.bevel(b, BLACK, BLACK);
        for (dx, dy) in [(0, 0), (b.w - 1, 0), (0, b.h - 1), (b.w - 1, b.h - 1)] {
            self.c.put(b.x + dx, b.y + dy, FACE); // скруглённые углы
        }
        let px = self.fs(13);
        let lines = self.g.fonts.wrap(&self.s.balloon, b.w - self.u(46), px, false, 3);
        let lh = self.u(16);
        let total = lh * lines.len() as i32;
        let mut y = b.y + (b.h - total) / 2;
        for l in &lines {
            let base = self.g.fonts.center_base(y, lh, px);
            self.text(b.x + self.u(10), base, l, BLACK, px, false);
            y += lh;
        }
        // «⋯» — список проблем; пока список открыт, кнопка нажата
        let down = self.down(Hit::BalloonMore) || self.s.popup == Popup::Problems;
        if down {
            self.c.pressed(close, FACE)
        } else {
            self.c.raised(close, if self.hover(Hit::BalloonMore) { 0xDCD8D0 } else { FACE })
        }
        // три точки рисуем сами, ровно по середине кнопки: знак «…» из шрифта сидит у нижнего края строки
        let (dot, gap) = (self.u(2).max(2), self.u(2).max(1));
        let (x0, y0) = (close.x + (close.w - 3 * dot - 2 * gap) / 2, close.y + (close.h - dot) / 2);
        let shift = i32::from(down); // нажатая кнопка — содержимое на точку вправо-вниз, как у остальных
        for i in 0..3 {
            self.c.fill(Rect::new(x0 + i * (dot + gap) + shift, y0 + shift, dot, dot), BLACK);
        }
    }

    /// Кнопка «⋯» в правом верхнем углу реплики кота.
    fn balloon_more_rect(&self, g: &Geo) -> Rect {
        let r = g.balloon;
        Rect::new(r.right() - self.u(22), r.y + self.u(5), self.u(17), self.u(17))
    }

    // ── вкладки ──
    /// Насколько вкладка i «поднята» (0 — лежит, 1 — выбрана), с анимацией переключения.
    fn tab_up(&self, i: usize) -> f32 {
        let sel = self.s.tab as usize == i;
        let Some((prev, t0)) = self.s.tab_anim else { return if sel { 1.0 } else { 0.0 } };
        let x = (t0.elapsed().as_secs_f32() / TAB_ANIM.as_secs_f32()).clamp(0.0, 1.0);
        let e = 1.0 - (1.0 - x) * (1.0 - x) * (1.0 - x); // плавно тормозит в конце
        if sel {
            e
        } else if prev as usize == i {
            1.0 - e
        } else {
            0.0
        }
    }

    /// Вкладки как в Python-версии (gui_xp.py): лежащая — ниже на 8, темнее (#c9c5bd),
    /// поднятая — выше, шире, жирный текст, светлая и «открыта» в панель под ней.
    /// При переключении новая плавно поднимается, старая опускается.
    fn tabs(&mut self, g: &Geo) {
        let r = g.tabs;
        let px = self.fs(14);
        let counts: Vec<usize> = (0..N_TABS)
            .map(|i| match CATS.get(i) {
                Some(cat) => self
                    .s
                    .checks
                    .iter()
                    .chain(self.s.speed_rows())
                    .filter(|c| c.key == cat.key() && unit_on(c.unit) && matches!(c.status.as_str(), "bad" | "warn"))
                    .count(),
                None => 0,
            })
            .collect();
        let lerp = |a: i32, b: i32, t: f32| a + ((b - a) as f32 * t).round() as i32;
        let mut rects = Vec::new();
        let mut x = r.x;
        // вкладок много: подпись только у выбранной, у остальных значок (и число проблем, если есть);
        // название — во всплывающей подсказке
        for (i, &count) in counts.iter().enumerate().take(N_TABS) {
            let up = self.tab_up(i);
            let label = if up > 0.5 {
                if count > 0 {
                    format!("{} ({})", crate::i18n::tr(tab_name(i)), count)
                } else {
                    tab_name(i).to_string()
                }
            } else if count > 0 {
                format!("({})", count)
            } else {
                String::new()
            };
            let pad = lerp(self.u(8), self.u(12), up);
            let isz = self.u(30);
            let tw = if label.is_empty() { 0 } else { self.u(6) + self.width(&label, px, up > 0.5) + 2 };
            let w = pad * 2 + isz + tw;
            let top = r.y + lerp(self.u(8), 0, up);
            let tr = Rect::new(x, top, w, r.bottom() - top);
            rects.push((tr, up, label, isz, pad));
            self.hit(tr, Hit::Tab(i as u8));
            x += w;
        }
        if !self.painting(r) {
            return;
        }
        // основание: белая линия панели, под выбранной — разрыв
        self.c.hline(r.x, r.bottom() - 1, r.w, WHITE);
        // сначала лежащие, потом поднятые — поднятая перекрывает соседей
        let mut order: Vec<usize> = (0..N_TABS).collect();
        order.sort_by(|a, b| rects[*a].1.partial_cmp(&rects[*b].1).unwrap_or(std::cmp::Ordering::Equal));
        for i in order {
            let (tr, up, ref label, isz, pad) = rects[i];
            let hover = up < 0.5 && self.hover(Hit::Tab(i as u8));
            let low = if hover { 0xDCD8D0 } else { 0xC9C5BD };
            let face = mix(low, FACE, up);
            self.c.fill(tr, face);
            // рамка: белый верх-лево, тёмный (#404040) право, внутри светлый (#dfdfdf) отблеск
            self.c.hline(tr.x, tr.y, tr.w, WHITE);
            self.c.vline(tr.x, tr.y, tr.h, WHITE);
            self.c.vline(tr.right() - 1, tr.y, tr.h, DARK);
            self.c.hline(tr.x + 1, tr.y + 1, tr.w - 2, LIGHT);
            self.c.vline(tr.x + 1, tr.y + 1, tr.h - 1, LIGHT);
            if up > 0.5 {
                self.c.hline(tr.x + 1, tr.bottom() - 1, tr.w - 2, face); // открыта вниз
            }
            let iy = tr.y + (tr.h - isz) / 2;
            self.icon(tab_icon(i), tr.x + pad, iy, isz);
            let base = self.g.fonts.center_base(tr.y, tr.h, px);
            self.text(tr.x + pad + isz + self.u(6), base, label, BLACK, px, up > 0.5);
        }
    }

    // ── скорость ──
    fn speed(&mut self, g: &Geo) {
        let r = g.speed;
        let bw = self.u(130);
        let strip = Rect::new(r.x, r.y, r.w - bw - self.u(6), r.h);
        let btn = Rect::new(r.right() - bw, r.y, bw, r.h);
        self.hit(strip, Hit::Speed);
        self.hit(btn, Hit::Check);
        if !self.painting(r) {
            return;
        }
        self.c.sunken(strip, if self.hover(Hit::Speed) { 0xF4F4F0 } else { FACE });
        let f = |v: Option<f64>| v.map(|x| format!("{x:.0}")).unwrap_or("—".into());
        let v = self.s.speed_vals;
        let mut line = format!("↓ {}   ↑ {} Мбит/с · пинг {} мс", f(v[0]), f(v[1]), f(v[2]));
        let px = self.fs(13);
        if let Some(l) = self.s.speed_live {
            let name = match l.phase {
                SpeedPhase::Ping => "пинг",
                SpeedPhase::Down => "качаю",
                SpeedPhase::Up => "отдаю",
            };
            line = format!("{line}  ({name}…)");
            // зелёные «кубики» прогресса: три этапа подряд
            let idx = match l.phase {
                SpeedPhase::Ping => 0.0,
                SpeedPhase::Down => 1.0,
                SpeedPhase::Up => 2.0,
            };
            let total = ((idx + l.fraction.clamp(0.0, 1.0)) / 3.0).clamp(0.0, 1.0);
            let pw = self.u(120);
            let pr = Rect::new(strip.right() - pw - self.u(8), strip.y + self.u(6), pw, strip.h - self.u(12));
            self.c.sunken(pr, WHITE);
            let inner = pr.inset(self.u(3));
            let (bwid, gap) = (self.u(7), self.u(2));
            let n = ((inner.w + gap) / (bwid + gap)) as f64;
            let fill = (n * total).round() as i32;
            for b in 0..fill {
                self.c.fill(Rect::new(inner.x + b * (bwid + gap), inner.y, bwid, inner.h), 0x2FB62F);
            }
        }
        self.text_l(strip, self.u(10), &line, BLACK, px, false);
        let down = self.down(Hit::Check);
        if down {
            self.c.pressed(btn, 0xC8C4BC)
        } else {
            self.c.raised(btn, if self.hover(Hit::Check) { 0xDCD8D0 } else { FACE })
        }
        let isz = self.u(20);
        let sh = if down { self.s.k } else { 0 };
        self.icon("refresh", btn.x + self.u(10) + sh, btn.y + (btn.h - isz) / 2 + sh, isz);
        let tr = Rect::new(btn.x + self.u(26) + sh, btn.y + sh, btn.w - self.u(26), btn.h);
        self.text_c(tr, "Проверить", BLACK, px, false);
    }

    // ── полоса прокрутки ──
    fn scrollbar(&mut self, r: Rect, id: u8, content: i32, view: i32, off: i32) {
        let bw = r.w;
        let up = Rect::new(r.x, r.y, bw, bw);
        let dn = Rect::new(r.x, r.bottom() - bw, bw, bw);
        let track = Rect::new(r.x, r.y + bw, bw, r.h - 2 * bw);
        self.hit(up, Hit::ScrollUp(id));
        self.hit(dn, Hit::ScrollDown(id));
        self.hit(track, Hit::Track(id));
        let tl = track.h;
        let thumb_h = if content <= view { tl } else { (tl * view / content.max(1)).max(bw).min(tl) };
        let max = (content - view).max(1);
        let ty = track.y + if content <= view { 0 } else { (tl - thumb_h) * off / max };
        let thumb = Rect::new(track.x, ty, bw, thumb_h);
        if content > view {
            self.hit(thumb, Hit::Thumb(id));
        }
        if !self.painting(r) {
            return;
        }
        self.c.fill(track, 0xE9E7E1);
        if content > view {
            self.c.raised(thumb, FACE);
        }
        for (b, dir, h) in [(up, 0u8, Hit::ScrollUp(id)), (dn, 1u8, Hit::ScrollDown(id))] {
            if self.down(h) {
                self.c.pressed(b, FACE)
            } else {
                self.c.raised(b, FACE)
            }
            self.c.arrow(b.x + b.w / 2, b.y + b.h / 2, self.u(3), dir, BLACK);
        }
    }

    // ── таблица ──
    fn table(&mut self, g: &Geo) {
        let r = g.table;
        let k = self.s.k;
        if self.painting(r) {
            self.c.sunken(r, WHITE);
        }
        let inner = r.inset(2 * k);
        let sbw = 17 * k;
        let head = Rect::new(inner.x, inner.y, inner.w, 22 * k);
        let cols = self.columns(inner.w - sbw);
        let titles = if self.s.tab == SETTINGS_TAB {
            ["Показатель", "Что проверяет", ""]
        } else {
            ["Проверка", "Статус", "Действие"]
        };
        // «Игнорировать всё» — в заголовке колонки «Действие» (действие сразу над всеми строками), когда есть
        // что игнорировать или что вернуть; иначе там просто «Действие»
        let ign_label = if self.s.tab == SETTINGS_TAB { None } else { self.s.ignore_all_label() };
        let ign = Rect::new(inner.x + cols[2].0, head.y, cols[2].1, head.h);
        if ign_label.is_some() {
            self.hit(ign, Hit::IgnoreAll);
        }
        if self.painting(head) {
            let px = self.fs(13);
            for (i, t) in titles.iter().enumerate() {
                let cr = Rect::new(inner.x + cols[i].0, head.y, cols[i].1, head.h);
                if i == 2 {
                    if let Some(l) = ign_label {
                        let l = self.g.fonts.fit(l, cr.w - 10 * k, px, false);
                        self.button(cr, &l, Hit::IgnoreAll, true, false);
                        continue;
                    }
                }
                self.c.raised(cr, FACE);
                self.text_l(cr, 8 * k, t, BLACK, px, false);
            }
            self.c.raised(Rect::new(inner.x + cols[2].0 + cols[2].1, head.y, sbw, head.h), FACE);
        }
        let view = Rect::new(inner.x, head.bottom(), inner.w - sbw, inner.bottom() - head.bottom());
        let off = self.s.scroll[0];
        let rh = 26 * k;
        let px = self.fs(13);
        let old = self.c.clip;
        self.c.clip = old.intersect(view);
        if self.s.rows.is_empty() {
            let msg = if self.s.checking { "Проверяю…" } else { "Нет данных" };
            self.text_l(Rect::new(view.x, view.y, view.w, rh), 8 * k, msg, BLACK, px, false);
        }
        for (i, row) in self.s.rows.iter().enumerate() {
            let rr = Rect::new(view.x, view.y + i as i32 * rh - off, view.w, rh);
            let vis = rr.intersect(view);
            if vis.is_empty() {
                continue;
            }
            self.hit(vis, Hit::Row(i as u16));
            // кнопка — у красных и жёлтых строк; и всегда — у действий «по просьбе» (поиск и уборка копий, эталон
            // тем, закрыть ключи от других): их строки спокойные (сведения или «в порядке»), а без кнопки
            // действие было бы недоступно
            const ON_DEMAND: [&str; 6] = ["dupes_scan", "dupes_trash", "snapshot", "footprint_lock", "footprint_history", "footprint_chats"];
            let show_fix = !row.fixes.is_empty()
                && (matches!(row.status.as_str(), "bad" | "warn")
                    || row.title.starts_with("Канал")
                    || row.key == "settings"
                    // свои действия (custom, «my_…») и кнопка-список «menu» — тоже «по просьбе»
                    || row.fixes.first().is_some_and(|f| ON_DEMAND.contains(&f.id.as_str()) || f.id == "menu" || f.id.starts_with("my_")));
            let mut btn = Rect::new(view.x + cols[2].0 + 4 * k, rr.y + 2 * k, cols[2].1 - 8 * k, rh - 4 * k);
            // «Игнорировать» — у красных и жёлтых строк; у игнорируемой — «Не игнорировать» (вместо починки)
            let ignored = self.s.tab != SETTINGS_TAB && self.s.ignored.contains(&row.title);
            let show_fix = show_fix && !ignored;
            let can_ignore = self.s.tab != SETTINGS_TAB && (ignored || matches!(row.status.as_str(), "bad" | "warn"));
            // рядом с починкой — маленькая квадратная «×», без починки — кнопка во всю ширину
            let ign = if can_ignore && show_fix {
                let side = btn.h;
                btn.w -= side + 4 * k;
                Rect::new(btn.right() + 4 * k, btn.y, side, side)
            } else {
                btn
            };
            if show_fix {
                self.hit(btn.intersect(view), Hit::Fix(i as u16));
            }
            if can_ignore {
                self.hit(ign.intersect(view), Hit::Ignore(i as u16));
            }
            if !self.painting(vis) {
                continue;
            }
            let hov = self.hover(Hit::Row(i as u16)) || self.hover(Hit::Fix(i as u16)) || self.hover(Hit::Ignore(i as u16));
            if hov {
                self.c.fill(rr, 0xEEF3FB);
            }
            self.c.hline(rr.x, rr.bottom() - 1, rr.w, 0xECEBE6);
            self.status_icon(&row.status, rr.x + 6 * k, rr.y + (rh - 18 * k) / 2, 18 * k, false);
            let t = self.g.fonts.fit(&row.title, cols[0].1 - 36 * k, px, false);
            self.text_l(Rect::new(rr.x + 32 * k, rr.y, rr.w, rh), 0, &t, BLACK, px, false);
            let v = self.g.fonts.fit(&row.value, cols[1].1 - 14 * k, px, false);
            self.text_l(Rect::new(rr.x + cols[1].0, rr.y, cols[1].1, rh), 8 * k, &v, status_color(&row.status), px, false);
            if show_fix {
                let menu = row.fixes.first().is_some_and(|f| f.id == "menu");
                let label = row.fixes.first().map(|f| crate::i18n::tr(&f.label)).unwrap_or_default();
                let label = if menu { format!("{} ▾", self.g.fonts.fit(&label, btn.w - 26 * k, px, false)) } else { label.to_string() };
                let label = self.g.fonts.fit(&label, btn.w - 12 * k, px, false);
                self.button(btn, &label, Hit::Fix(i as u16), true, false);
            }
            if can_ignore {
                let label = if ignored {
                    "Не игнорировать"
                } else if show_fix {
                    "×"
                } else {
                    "Игнорировать"
                };
                let label = self.g.fonts.fit(label, ign.w - 6 * k, px, false);
                self.button(ign, &label, Hit::Ignore(i as u16), true, false);
            }
            if !show_fix && !can_ignore {
                self.text_l(Rect::new(rr.x + cols[2].0, rr.y, cols[2].1, rh), 8 * k, "—", BLACK, px, false);
            }
        }
        self.c.clip = old;
        let content = self.s.table_rows() * rh;
        let bar = Rect::new(inner.right() - sbw, head.bottom(), sbw, inner.bottom() - head.bottom());
        self.scrollbar(bar, 0, content, view.h, off);
    }

    /// Колонки таблицы: (сдвиг, ширина) для «Проверка», «Статус», «Действие».
    fn columns(&self, total: i32) -> [(i32, i32); 3] {
        let k = self.s.k;
        let c0 = (230 * k).min(total * 40 / 100);
        let c2 = (170 * k).min(total * 32 / 100);
        [(0, c0), (c0, total - c0 - c2), (total - c2, c2)]
    }

    // ── журнал ──
    fn log(&mut self, g: &Geo) {
        let r = g.log;
        if r.is_empty() {
            return;
        }
        // граница с таблицей (как разделитель в Python: белый верх, серый низ)
        let sp = Rect::new(r.x, g.table.bottom(), r.w, r.y - g.table.bottom());
        self.hit(sp, Hit::Split);
        if self.painting(sp) {
            let hot = self.hover(Hit::Split) || self.s.split_drag.is_some();
            self.c.fill(sp, if hot { 0xC8C4BC } else { FACE });
            self.c.hline(sp.x, sp.y + self.s.k, sp.w, WHITE);
            self.c.hline(sp.x, sp.bottom() - 1 - self.s.k, sp.w, SHADOW);
            // «насечка» по центру, чтобы было видно, что тянется
            let cx = sp.x + sp.w / 2;
            for d in [-6, -3, 0, 3, 6] {
                self.c.fill(Rect::new(cx + d * self.s.k, sp.y + sp.h / 2 - self.s.k / 2, self.s.k.max(1), self.s.k.max(1)), SHADOW);
            }
        }
        let k = self.s.k;
        if self.painting(r) {
            self.c.sunken(r, WHITE);
        }
        let inner = r.inset(2 * k);
        let sbw = 17 * k;
        let view = Rect::new(inner.x, inner.y, inner.w - sbw, inner.h);
        let lh = 16 * k;
        let off = self.s.scroll[1];
        let old = self.c.clip;
        self.c.clip = old.intersect(view);
        if self.painting(view) {
            let px = self.fs(12);
            let first = (off / lh).max(0) as usize;
            let n = (view.h / lh + 2) as usize;
            for (j, line) in self.s.log.iter().enumerate().skip(first).take(n) {
                let y = view.y + 2 * k + j as i32 * lh - off;
                let l = self.g.fonts.fit(line, view.w - 10 * k, px, false);
                let base = self.g.fonts.center_base(y, lh, px);
                self.text(view.x + 6 * k, base, &l, BLACK, px, false);
            }
        }
        self.c.clip = old;
        let content = self.s.log.len() as i32 * lh + 4 * k;
        self.scrollbar(Rect::new(inner.right() - sbw, inner.y, sbw, inner.h), 1, content, view.h, off);
    }

    // ── строка состояния ──
    fn statusbar(&mut self, g: &Geo) {
        let px = self.fs(13);
        let real: Vec<&Check> = self.s.checks.iter().chain(self.s.speed_rows()).filter(|c| c.status != "info").collect();
        let ok = real.iter().filter(|c| c.status == "ok").count();
        let bad = real.iter().filter(|c| c.status == "bad").count();
        let warn = real.iter().filter(|c| c.status == "warn").count();
        let unk = self.s.checks.iter().chain(self.s.speed_rows()).filter(|c| c.unchecked).count();
        let s1 = if self.s.checking {
            "Проверяю…".to_string()
        } else if unk > 0 {
            format!("Проверка завершена · в порядке: {ok} из {} · проблем: {bad} · предупреждений: {warn} · не проверено: {unk}", real.len())
        } else {
            format!("Проверка завершена · в порядке: {ok} из {} · проблем: {bad} · предупреждений: {warn}", real.len())
        };
        // проверки идут по расписанию (sched.rs): сеть часто, остальное реже — «следующая через» больше не одна
        let s2 = match self.s.last_check {
            Some(t) => {
                let tm = localtime(t);
                format!("Обновлено в {:02}:{:02}:{:02} · сеть проверяю постоянно, остальное реже", tm.hour, tm.min, tm.sec)
            }
            None => "Первая проверка…".to_string(),
        };
        let s3 = self.s.status3.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" | ");
        let texts = [s1, s2, s3];
        self.hit(g.status[1], Hit::Status(3));
        if self.hits.is_some() {
            // части третьей ячейки — каждая со своей подсказкой
            let (r, px3) = (g.status[2], px);
            let mut x = r.x + 7 * self.s.k;
            let sep = self.width(" | ", px3, false);
            for (kind, t) in self.s.status3.clone() {
                let w = self.width(&t, px3, false);
                let part = Rect::new(x, r.y, w.min(r.right() - x), r.h);
                self.hit(part, Hit::Status(kind));
                x += w + sep;
            }
        }
        for (i, t) in texts.iter().enumerate() {
            let r = g.status[i];
            if !self.painting(r) {
                continue;
            }
            // как .sunken в Python: серый/белый снаружи, тёмный/светлый внутри
            self.c.bevel(r, SHADOW, WHITE);
            self.c.bevel(r.inset(1), DARK, LIGHT);
            let fit = self.g.fonts.fit(t, r.w - 14 * self.s.k, px, false);
            self.text_l(r, 7 * self.s.k, &fit, BLACK, px, false);
        }
    }

    /// Уголок для изменения размера (как в Windows XP): точки лесенкой в правом нижнем углу.
    fn size_grip(&mut self) {
        let k = self.s.k;
        let r = Rect::new(self.s.w - 16 * k, self.s.h - 16 * k, 16 * k, 16 * k);
        if !self.painting(r) {
            return;
        }
        self.c.fill(r, FACE);
        for i in 0..3 {
            for j in 0..=i {
                let (x, y) = (r.right() - (3 + 4 * j) * k - 2 * k, r.bottom() - (3 + 4 * (i - j)) * k - 2 * k);
                self.c.fill(Rect::new(x + k, y + k, 2 * k, 2 * k), WHITE);
                self.c.fill(Rect::new(x, y, 2 * k, 2 * k), SHADOW);
            }
        }
    }

    // ── всплывающее поверх всего ──
    fn overlay(&mut self) {
        let is_open = self.s.popup != Popup::None;
        if is_open || self.s.dialog.is_some() || self.s.spravka.is_some() || self.s.picker.is_some() {
            // подложка: клик мимо закрывает меню, а при окне вопроса блокирует всё остальное
            let whole = Rect::new(0, 0, self.s.w, self.s.h);
            if self.s.dialog.is_some() || self.s.spravka.is_some() || self.s.picker.is_some() {
                self.hit(whole, Hit::Block);
            } else {
                self.hit(whole, Hit::Dismiss);
                // строка меню остаётся живой, пока меню открыто
                let bar = self.geo.menubar;
                for (i, r) in self.menu_rects().into_iter().enumerate() {
                    self.hit(r.intersect(bar), Hit::Menu(i as u8));
                }
                let g = self.geo.clone();
                self.claude_hits(&g);
                let t6 = g.tools[TOOL_HEAL as usize];
                self.hit(t6, Hit::Tool(TOOL_HEAL));
            }
        }
        self.popup();
        self.spravka();
        self.dialog();
        self.picker();
        self.tooltip();
    }

    /// Окно выбора цвета.
    fn picker(&mut self) {
        let Some((hue, sat, val)) = self.s.picker.as_ref().map(|p| (p.hue, p.sat, p.val)) else { return };
        let k = self.s.k;
        let g = self.s.pick_geo();
        let r = g.win;
        // области нажатий (нужны и при пустом холсте): кольцо целиком, поверх него квадрат
        self.hit(Rect::new(g.cx - g.r_out, g.cy - g.r_out, 2 * g.r_out, 2 * g.r_out), Hit::PickRing);
        self.hit(g.square, Hit::PickSquare);
        for (i, p) in g.presets.iter().enumerate() {
            self.hit(*p, Hit::PickPreset(i as u8));
        }
        if !self.painting(r) && self.hits.is_none() {
            return;
        }
        self.c.fill(Rect::new(r.x + 3 * k, r.y + 3 * k, r.w, r.h), 0x707070);
        self.c.raised(r, FACE);
        let tb = Rect::new(r.x + 3 * k, r.y + 3 * k, r.w - 6 * k, 22 * k);
        self.c.gradient_h(tb, &[(0.0, 0x0A246A), (1.0, 0xA6CAF0)]);
        self.text_l(tb, 6 * k, "Цвет", WHITE, self.fs(13), true);
        // кольцо оттенков
        let (ro2, ri2) = ((g.r_out * g.r_out) as f32, (g.r_in * g.r_in) as f32);
        for y in -g.r_out..=g.r_out {
            for x in -g.r_out..=g.r_out {
                let d2 = (x * x + y * y) as f32;
                if d2 <= ro2 && d2 >= ri2 {
                    self.c.put(g.cx + x, g.cy + y, hsv_rgb((y as f32).atan2(x as f32).to_degrees(), 1.0, 1.0));
                }
            }
        }
        // квадрат: вправо — насыщеннее, вверх — ярче
        let q = g.square;
        self.c.sunken(q.inset(-2 * k), WHITE);
        for y in 0..q.h {
            let v = 1.0 - y as f32 / (q.h - 1).max(1) as f32;
            for x in 0..q.w {
                self.c.put(q.x + x, q.y + y, hsv_rgb(hue, x as f32 / (q.w - 1).max(1) as f32, v));
            }
        }
        // метки: на кольце — выбранный оттенок, в квадрате — выбранная точка
        let rm = (g.r_out + g.r_in) as f32 / 2.0;
        let (mx, my) = (g.cx + (rm * hue.to_radians().cos()) as i32, g.cy + (rm * hue.to_radians().sin()) as i32);
        let (sx, sy) = (q.x + (sat * (q.w - 1) as f32) as i32, q.y + ((1.0 - val) * (q.h - 1) as f32) as i32);
        for (px, py) in [(mx, my), (sx, sy)] {
            let m = Rect::new(px - 5 * k, py - 5 * k, 10 * k, 10 * k);
            self.c.bevel(m, BLACK, BLACK);
            self.c.bevel(m.inset(k), WHITE, WHITE);
        }
        // образец и его код
        let rgb = hsv_rgb(hue, sat, val);
        self.c.sunken(g.sample, rgb);
        let code = format!("#{rgb:06X}");
        let base = self.g.fonts.center_base(g.sample.bottom() + 6 * k, 18 * k, self.fs(13));
        self.text(g.sample.x, base, &code, BLACK, self.fs(13), false);
        for (i, p) in g.presets.iter().enumerate() {
            self.c.sunken(*p, PICK_PRESETS[i]);
        }
        self.button(g.ok, "ОК", Hit::PickOk, true, true);
        self.button(g.cancel, "Отмена", Hit::PickCancel, true, false);
    }

    /// Окно «Справка от Мяудоктора»: лист бумаги с прокруткой, «Сохранить как картинку…», «Закрыть».
    fn spravka(&mut self) {
        let s = self.s;
        let Some(sp) = s.spravka.as_ref() else { return };
        let (k, g) = (s.k, s.sp_geo());
        let off = s.scroll[2];
        if self.painting(g.win.inset(-4 * k)) {
            self.c.fill(Rect::new(g.win.x + 3 * k, g.win.y + 3 * k, g.win.w, g.win.h), 0x707070);
            self.c.raised(g.win, FACE);
            self.c.gradient_h(g.title, &[(0.0, 0x0A246A), (1.0, 0xA6CAF0)]);
            let ttl = if sp.analytics.is_some() {
                "Медкарта расхода ИИ".to_string()
            } else {
                format!("Справка № {} — {}", sp.doc.number, spravka::DOCTOR)
            };
            self.text_l(Rect::new(g.title.x, g.title.y, g.title.w - 24 * k, g.title.h), 6 * k, &ttl, WHITE, self.fs(13), true);
            self.c.sunken(g.frame, 0x9C9A94);
            let old = self.c.clip;
            self.c.clip = old.intersect(g.view);
            spravka::draw(&sp.page, self.c, &mut self.g.fonts, g.view.x, g.view.y - off);
            self.c.clip = old;
        }
        // кнопки и полоса прокрутки сами записывают области нажатий (и при пустом холсте)
        self.scrollbar(g.bar, 2, sp.page.h, g.view.h, off);
        self.button(g.close, "×", Hit::SpravkaX, true, false);
        self.button(g.save, "Сохранить как картинку…", Hit::SpravkaSave, true, false);
        self.button(g.done, "Закрыть", Hit::SpravkaClose, true, true);
    }

    /// Размер и положение подсказки (None — подсказки нет).
    fn tip_geom(&mut self) -> Option<(Rect, Vec<String>)> {
        let s = self.s;
        let tip = s.tip.as_ref()?;
        let k = s.k;
        let px = self.fs(12);
        // подсказка из нескольких строк (история внешнего IP) — шире и длиннее обычной: запись не должна рваться пополам
        let (maxw, max_lines) = if tip.text.contains('\n') { (560, 10) } else { (340, 8) };
        let lines = self.g.fonts.wrap(&tip.text, maxw * k, px, false, max_lines);
        let mut w = 0;
        for l in &lines {
            w = w.max(self.g.fonts.width(l, px, false));
        }
        let (w, h) = (w + 12 * k, lines.len() as i32 * 16 * k + 8 * k);
        let x = (tip.x + 12 * k).min(s.w - w - 2 * k).max(0);
        let below = tip.y + 22 * k;
        let y = if below + h > s.h { (tip.y - h - 4 * k).max(0) } else { below };
        Some((Rect::new(x, y, w, h), lines))
    }

    fn tooltip(&mut self) {
        let Some((r, lines)) = self.tip_geom() else { return };
        if !self.painting(r) {
            return;
        }
        self.c.fill(r, TIP);
        self.c.bevel(r, BLACK, BLACK);
        let (k, px) = (self.s.k, self.fs(12));
        for (i, l) in lines.iter().enumerate() {
            let line = Rect::new(r.x + 6 * k, r.y + 4 * k + i as i32 * 16 * k, r.w, 16 * k);
            self.text_l(line, 0, l, BLACK, px, false);
        }
    }

    fn overlay_rect(&mut self) -> Rect {
        let mut r = self.popup_rect();
        if self.s.dialog.is_some() {
            r = r.union(self.dialog_rect());
        }
        if self.s.picker.is_some() {
            r = r.union(self.s.pick_geo().win.inset(-4 * self.s.k));
        }
        if self.s.spravka.is_some() {
            r = r.union(self.s.sp_geo().win.inset(-4 * self.s.k));
        }
        if let Some((tr, _)) = self.tip_geom() {
            r = r.union(tr);
        }
        r
    }

    /// Сетка списка из `n` пунктов: (строк в колонке, колонок, ширина колонки). Колонок столько, чтобы список влез
    /// в окно по высоте; если при этом он не влезает в отведённую ширину `avail`, колонки сужаются (подписи тогда
    /// обрезаются многоточием) — список никогда не уходит за край окна.
    fn list_grid(&self, n: usize, natural: i32, avail: i32) -> (i32, i32, i32) {
        let k = self.s.k;
        let fit = ((self.s.h - 14 * k) / (24 * k)).max(3);
        let n = n.max(1) as i32;
        let cols = (n + fit - 1) / fit;
        let per = (n + cols - 1) / cols; // ровные колонки
        (per, cols, natural.min(((avail - 6 * k) / cols).max(40 * k)))
    }

    /// Первый список строки: (место, строк в колонке, ширина колонки). Под кнопкой строки, правым краем к ней;
    /// не помещается вниз — над кнопкой; не помещается и так — прижат к краю окна.
    fn first_rect(&mut self, row: u16) -> (Rect, i32, i32) {
        let k = self.s.k;
        let px = self.fs(14);
        let items = self.s.first_list(row);
        let mut natural = 0;
        for (_, l, more) in &items {
            natural = natural.max(self.width(l, px, false) + if *more { 16 * k } else { 0 });
        }
        let b = self.s.fix_anchor;
        let natural = (natural + 38 * k).max(b.w - 6 * k);
        let (per, cols, cw) = self.list_grid(items.len(), natural, self.s.w - 8 * k);
        let (w, h) = (cols * cw + 6 * k, per * 24 * k + 6 * k);
        let y = if b.bottom() + 2 * k + h <= self.s.h - 4 * k {
            b.bottom() + 2 * k
        } else if b.y - 2 * k - h >= 4 * k {
            b.y - 2 * k - h
        } else {
            (self.s.h - h - 4 * k).max(4 * k)
        };
        (Rect::new((b.right() - w).clamp(4 * k, (self.s.w - w - 4 * k).max(4 * k)), y, w, h), per, cw)
    }

    /// Второй список (после пункта `m`): (место, строк в колонке, ширина колонки). Слева от первого списка — тот
    /// стоит у правого края окна, — верхом к своему пункту; слева тесно (узкое окно) — поверх, по середине окна.
    fn more_rect(&mut self, row: u16, m: u16) -> (Rect, i32, i32) {
        let k = self.s.k;
        let px = self.fs(14);
        let (first, first_per, _) = self.first_rect(row);
        let items = self.s.more_list(row, m);
        let mut natural = 0;
        for (_, l) in &items {
            natural = natural.max(self.width(l, px, false));
        }
        let natural = natural + 22 * k;
        let left = first.x - 6 * k;
        let beside = left >= natural.min(220 * k) + 6 * k;
        let (per, cols, cw) = self.list_grid(items.len(), natural, if beside { left } else { self.s.w - 8 * k });
        let (w, h) = (cols * cw + 6 * k, per * 24 * k + 6 * k);
        let x = if beside { (first.x - 2 * k - w).max(4 * k) } else { ((self.s.w - w) / 2).max(4 * k) };
        let pos = self.s.first_list(row).iter().position(|(i, _, _)| *i == m as usize).unwrap_or(0) as i32;
        let y = (first.y + (pos % first_per.max(1)) * 24 * k).clamp(4 * k, (self.s.h - h - 4 * k).max(4 * k));
        (Rect::new(x, y, w, h), per, cw)
    }

    /// Списки действий строки: первый и, если раскрыт пункт `open`, рядом второй.
    fn row_lists(&mut self, row: u16, open: Option<u16>) {
        let k = self.s.k;
        let px = self.fs(14);
        let (r, per, cw) = self.first_rect(row);
        self.c.fill(Rect::new(r.x + 2 * k, r.y + 2 * k, r.w, r.h), 0x707070); // тень
        self.c.raised(r, FACE);
        for (n, (idx, label, more)) in self.s.first_list(row).iter().enumerate() {
            let (col, line) = (n as i32 / per, n as i32 % per);
            let ir = Rect::new(r.x + 3 * k + col * cw, r.y + 3 * k + line * 24 * k, cw, 24 * k);
            let h = Hit::FixItem(row, *idx as u16);
            self.hit(ir, h);
            // пункт, чей список сейчас раскрыт, остаётся выделенным
            let sel = self.hover(h) || (*more && open == Some(*idx as u16));
            if sel {
                self.c.fill(ir, SELECT);
            }
            let col = if sel { WHITE } else { BLACK };
            let label = self.g.fonts.fit(label, cw - if *more { 40 * k } else { 28 * k }, px, false);
            self.text_l(ir, 22 * k, &label, col, px, false);
            if *more {
                // треугольник «раскрывается вбок»
                let (ax, ay) = (ir.right() - 13 * k, ir.y + ir.h / 2);
                for i in 0..4 * k {
                    let half = 4 * k - 1 - i;
                    self.c.vline(ax + i, ay - half, half * 2 + 1, col);
                }
            }
        }
        let Some(m) = open else { return };
        let (r, per, cw) = self.more_rect(row, m);
        self.c.fill(Rect::new(r.x + 2 * k, r.y + 2 * k, r.w, r.h), 0x707070);
        self.c.raised(r, FACE);
        for (n, (idx, label)) in self.s.more_list(row, m).iter().enumerate() {
            let (col, line) = (n as i32 / per, n as i32 % per);
            let ir = Rect::new(r.x + 3 * k + col * cw, r.y + 3 * k + line * 24 * k, cw, 24 * k);
            let h = Hit::FixItem(row, *idx as u16);
            self.hit(ir, h);
            let hov = self.hover(h);
            if hov {
                self.c.fill(ir, SELECT);
            }
            let label = self.g.fonts.fit(label, cw - 14 * k, px, false);
            self.text_l(ir, 8 * k, &label, if hov { WHITE } else { BLACK }, px, false);
        }
    }

    fn popup_rect(&mut self) -> Rect {
        let k = self.s.k;
        let px = self.fs(14);
        match self.s.popup {
            Popup::None => Rect::default(),
            Popup::Menu(i) => {
                let items = menus();
                let Some((_, list)) = items.get(i as usize) else { return Rect::default() };
                let mut w = 0;
                for (l, _) in list {
                    w = w.max(self.width(l, px, false));
                }
                let mr = self.menu_rects().get(i as usize).copied().unwrap_or_default();
                let h: i32 = list.iter().map(|(_, a)| menu_item_h(*a)).sum();
                Rect::new(mr.x, mr.bottom(), w + 44 * k, h * k + 6 * k)
            }
            Popup::Heal => {
                let mut w = 0;
                for (_, l) in fixes::GENERAL {
                    w = w.max(self.width(l, px, false));
                }
                let h = fixes::GENERAL.len() as i32 * 24 * k + 6 * k;
                let t = self.geo.tools[TOOL_HEAL as usize];
                Rect::new(t.right() + 2 * k, t.bottom() - h, w + 44 * k, h)
            }
            Popup::Sessions => {
                let (_, sr) = self.claude_btn_rects(&self.geo.clone());
                let n = self.s.sessions.len().max(1) as i32;
                let w = (500 * k).min(self.s.w - 8 * k);
                let x = (sr.right() - w).max(4 * k);
                Rect::new(x, sr.bottom() + 2 * k, w, n * 40 * k + 8 * k)
            }
            // с запасом на тень; для списков строки это только область перерисовки — рисует их row_lists
            Popup::RowFixes(i) => self.first_rect(i).0.inset(-3 * k),
            Popup::RowMore(i, m) => self.first_rect(i).0.union(self.more_rect(i, m).0).inset(-3 * k),
            Popup::Problems => {
                // под кнопкой «⋯», правым краем к ней
                let list = self.s.problems();
                let mut w = self.width(NO_PROBLEMS, px, false);
                for (t, _, _) in &list {
                    w = w.max(self.width(t, px, false));
                }
                let b = self.balloon_more_rect(&self.geo.clone());
                let w = (w + 44 * k).min(self.s.w - 8 * k);
                Rect::new((b.right() - w).max(4 * k), b.bottom() + 2 * k, w, list.len().max(1) as i32 * 24 * k + 6 * k)
            }
        }
    }

    fn popup(&mut self) {
        let r = self.popup_rect();
        if r.is_empty() || !self.painting(r) && self.hits.is_none() {
            return;
        }
        match self.s.popup {
            Popup::RowFixes(row) => return self.row_lists(row, None),
            Popup::RowMore(row, m) => return self.row_lists(row, Some(m)),
            _ => {}
        }
        let k = self.s.k;
        self.c.fill(Rect::new(r.x + 2 * k, r.y + 2 * k, r.w, r.h), 0x707070); // тень
        self.c.raised(r, FACE);
        let px = self.fs(14);
        match self.s.popup {
            Popup::Menu(m) => {
                let list = menus().into_iter().nth(m as usize).map(|x| x.1).unwrap_or_default();
                let mut y = r.y + 3 * k;
                for (i, (label, act)) in list.iter().enumerate() {
                    let ir = Rect::new(r.x + 3 * k, y, r.w - 6 * k, menu_item_h(*act) * k);
                    y += ir.h;
                    if *act == MenuAct::Sep {
                        // вдавленная черта, как в меню Windows
                        let ly = ir.y + ir.h / 2 - k;
                        self.c.fill(Rect::new(ir.x + 2 * k, ly, ir.w - 4 * k, k), 0x808080);
                        self.c.fill(Rect::new(ir.x + 2 * k, ly + k, ir.w - 4 * k, k), WHITE);
                        continue;
                    }
                    let h = Hit::MenuItem(m, i as u8);
                    self.hit(ir, h);
                    let hov = self.hover(h);
                    if hov {
                        self.c.fill(ir, SELECT);
                    }
                    let (wst, wsz) = crate::widget_look::chosen();
                    let mark = matches!(act, MenuAct::ToggleLog) && self.s.log_vis
                        || matches!(act, MenuAct::WidgetStyle(i) if crate::widget_look::STYLES.get(*i as usize) == Some(&wst))
                        || matches!(act, MenuAct::WidgetSize(i) if (*i == 0) == (wsz == crate::widget_look::Size::Small))
                        || matches!(act, MenuAct::Freq(i) if *i == freq_now())
                        || matches!(act, MenuAct::AppAnim) && crate::prefs::app_anim()
                        || matches!(act, MenuAct::WidgetAnim) && crate::widget_look::anim_enabled()
                        || matches!(act, MenuAct::Tray) && crate::tray::enabled()
                        || matches!(act, MenuAct::TrayNum(n) if *n == crate::tray::number_choice())
                        || matches!(act, MenuAct::TrayWin(w) if *w == crate::tray::window_choice())
                        || matches!(act, MenuAct::LimitsNotify) && crate::tray::notify_on()
                        || matches!(act, MenuAct::TrayPic) && crate::tray::pic_on()
                        || matches!(act, MenuAct::TrayAnim) && crate::tray::anim_pref()
                        || matches!(act, MenuAct::TrayDots) && crate::tray::dots_on()
                        || matches!(act, MenuAct::TrayBlack) && crate::tray::black_on()
                        || matches!(act, MenuAct::TrayAgents(c) if *c == crate::tray::agents_choice())
                        || matches!(act, MenuAct::Lang(i) if *i == lang_now());
                    let col = if hov { WHITE } else { BLACK };
                    if mark {
                        self.text_l(Rect::new(ir.x, ir.y, 20 * k, ir.h), 6 * k, "✓", col, px, false);
                    }
                    self.text_l(ir, 22 * k, label, col, px, false);
                }
            }
            Popup::Heal => {
                for (i, (_, label)) in fixes::GENERAL.iter().enumerate() {
                    let ir = Rect::new(r.x + 3 * k, r.y + 3 * k + i as i32 * 24 * k, r.w - 6 * k, 24 * k);
                    let h = Hit::MenuItem(heal_menu(), i as u8); // те же пункты, что в меню «Лечение»
                    self.hit(ir, h);
                    let hov = self.hover(h);
                    if hov {
                        self.c.fill(ir, SELECT);
                    }
                    self.text_l(ir, 22 * k, label, if hov { WHITE } else { BLACK }, px, false);
                }
            }
            Popup::Sessions => self.sessions_list(r),
            Popup::RowFixes(_) | Popup::RowMore(..) => {} // нарисованы выше (row_lists)
            Popup::Problems => {
                let list = self.s.problems();
                if list.is_empty() {
                    self.text_l(Rect::new(r.x + 3 * k, r.y + 3 * k, r.w - 6 * k, 24 * k), 10 * k, NO_PROBLEMS, BLACK, px, false);
                }
                for (i, (title, status, _)) in list.iter().enumerate().take(250) {
                    let ir = Rect::new(r.x + 3 * k, r.y + 3 * k + i as i32 * 24 * k, r.w - 6 * k, 24 * k);
                    let h = Hit::Problem(i as u8);
                    self.hit(ir, h);
                    let hov = self.hover(h);
                    if hov {
                        self.c.fill(ir, SELECT);
                    }
                    self.status_icon(status, ir.x + 5 * k, ir.y + 6 * k, 12 * k, true);
                    self.text_l(ir, 22 * k, title, if hov { WHITE } else { BLACK }, px, false);
                }
            }
            Popup::None => {}
        }
    }

    fn sessions_list(&mut self, r: Rect) {
        let k = self.s.k;
        let px = self.fs(13);
        if self.s.sessions.is_empty() {
            self.text_l(Rect::new(r.x, r.y, r.w, 40 * k), 10 * k, "сессий нет", BLACK, px, false);
            return;
        }
        for (i, s) in self.s.sessions.iter().enumerate() {
            let row = Rect::new(r.x + 4 * k, r.y + 4 * k + i as i32 * 40 * k, r.w - 8 * k, 40 * k);
            self.status_icon(if s.live { "ok" } else { "off" }, row.x + 6 * k, row.y + 14 * k, 12 * k, true);
            let t = localtime(s.mtime as i64);
            let st = match s.status.as_str() {
                "busy" => " · думает",
                "idle" => " · ждёт",
                _ => "",
            };
            let short: String = s.id.trim_start_matches("session_").chars().take(8).collect();
            let l1 = format!("{} · {short}  {:02}.{:02} {:02}:{:02}{st}", crate::diag::agent_name(s.agent), t.mday, t.mon, t.hour, t.min);
            // «~» — только если путь начинается с домашней папки целиком (не «/home/u» в «/home/user2»)
            let shown = match crate::store::home_dir().and_then(|h| std::path::Path::new(&s.cwd).strip_prefix(&h).ok().map(|r| r.to_path_buf())) {
                Some(r) if r.as_os_str().is_empty() => "~".to_string(),
                Some(r) => format!("~/{}", r.display()),
                None => s.cwd.clone(),
            };
            let l2 = format!("{}  [{shown}]", s.title.chars().take(60).collect::<String>());
            let bw = 28 * k;
            let copy = Rect::new(row.right() - 2 * bw - 8 * k, row.y + 7 * k, bw, 26 * k);
            let open = Rect::new(row.right() - bw - 4 * k, row.y + 7 * k, bw, 26 * k);
            let maxw = copy.x - row.x - 28 * k;
            let a = self.g.fonts.fit(&l1, maxw, px, false);
            let b = self.g.fonts.fit(&l2, maxw, px, false);
            self.text(row.x + 24 * k, row.y + 16 * k, &a, BLACK, px, false);
            self.text(row.x + 24 * k, row.y + 33 * k, &b, SHADOW, px, false);
            self.button(copy, "", Hit::SessionCopy(i as u8), true, false);
            // значок «копировать»: два листа друг за другом
            let (cx, cy, q) = (copy.x + copy.w / 2, copy.y + copy.h / 2, 5 * k);
            self.c.bevel(Rect::new(cx - q, cy - q + k, 2 * q - 2 * k, 2 * q), BLACK, BLACK);
            self.c.fill(Rect::new(cx - q + 3 * k, cy - q - 2 * k, 2 * q - 2 * k, 2 * q), WHITE);
            self.c.bevel(Rect::new(cx - q + 3 * k, cy - q - 2 * k, 2 * q - 2 * k, 2 * q), BLACK, BLACK);
            self.button(open, "▶", Hit::SessionOpen(i as u8), true, false);
        }
    }

    fn dialog_geom(&mut self) -> (Rect, Vec<String>, Vec<String>) {
        let k = self.s.k;
        let Some(d) = self.s.dialog.as_ref() else { return (Rect::default(), Vec::new(), Vec::new()) };
        let (head, body, cmd) = (d.head.clone(), d.body.clone(), d.cmd.clone());
        let w = (if cmd.is_some() { 520 } else { 420 } * k).min(self.s.w - 20 * k);
        let tw = w - 80 * k;
        let hl = self.g.fonts.wrap(&head, tw, self.fs(14), true, 2);
        let mut bl = self.g.fonts.wrap(&body, tw, self.fs(13), false, 6);
        if let Some(c) = cmd {
            // «вручную»: подпись и команда (строки команды помечены в начале символом \u{1})
            bl.push(String::new());
            bl.push("Или вручную, в терминале:".into());
            for l in self.g.fonts.wrap(&c, tw - 12 * k, self.fs(13), false, 4) {
                bl.push(format!("\u{1}{l}"));
            }
        }
        let text_h = hl.len() as i32 * 20 * k + 6 * k + bl.len() as i32 * 17 * k;
        let h = 26 * k + 18 * k + text_h.max(40 * k) + 18 * k + 28 * k + 14 * k;
        let right = self.geo.right;
        let x = right.x + (right.w - w) / 2;
        let y = (right.y + 150 * k).min(self.s.h - h - 10 * k);
        (Rect::new(x, y, w, h), hl, bl)
    }

    fn dialog_rect(&mut self) -> Rect {
        self.dialog_geom().0
    }

    fn dialog(&mut self) {
        if self.s.dialog.is_none() {
            return;
        }
        let k = self.s.k;
        let (r, hl, bl) = self.dialog_geom();
        let Some(d) = self.s.dialog.as_ref() else { return };
        let (yes, no) = (d.yes_label.clone(), d.no_label.clone());
        let tb = Rect::new(r.x + 3 * k, r.y + 3 * k, r.w - 6 * k, 22 * k);
        // кнопки (области нажатий нужны и при пустом холсте)
        let bw = 110 * k;
        let by = r.bottom() - 14 * k - 28 * k;
        let mut bx = r.right() - 14 * k - bw;
        let no_r = Rect::new(bx, by, bw, 28 * k);
        bx -= bw + 10 * k;
        let yes_r = Rect::new(bx, by, bw, 28 * k);
        let has_cmd = d.cmd.is_some();
        let copy_r = Rect::new(r.x + 14 * k, by, 170 * k, 28 * k);
        if !self.painting(r) && self.hits.is_none() {
            return;
        }
        self.c.fill(Rect::new(r.x + 3 * k, r.y + 3 * k, r.w, r.h), 0x707070);
        self.c.raised(r, FACE);
        self.c.gradient_h(tb, &[(0.0, 0x0A246A), (1.0, 0xA6CAF0)]);
        self.text_l(tb, 6 * k, "Аптечка", WHITE, self.fs(13), true);
        self.status_icon("info", r.x + 16 * k, r.y + 44 * k, 32 * k, false);
        let mut y = r.y + 44 * k;
        for l in &hl {
            let base = self.g.fonts.center_base(y, 20 * k, self.fs(14));
            self.text(r.x + 64 * k, base, l, BLACK, self.fs(14), true);
            y += 20 * k;
        }
        y += 6 * k;
        // строки команды — на белом «утопленном» поле, как в окне терминала
        let cmd_rows: Vec<usize> = (0..bl.len()).filter(|i| bl[*i].starts_with('\u{1}')).collect();
        if let (Some(&a), Some(&b)) = (cmd_rows.first(), cmd_rows.last()) {
            let y0 = y + a as i32 * 17 * k - 2 * k;
            self.c.sunken(Rect::new(r.x + 60 * k, y0, r.w - 74 * k, (b - a + 1) as i32 * 17 * k + 4 * k), WHITE);
        }
        for l in &bl {
            let base = self.g.fonts.center_base(y, 17 * k, self.fs(13));
            match l.strip_prefix('\u{1}') {
                Some(c) => self.text(r.x + 66 * k, base, c, 0x003399, self.fs(13), false),
                None => self.text(r.x + 64 * k, base, l, BLACK, self.fs(13), false),
            }
            y += 17 * k;
        }
        if has_cmd {
            self.button(copy_r, "Копировать команду", Hit::DlgCopy, true, false);
        }
        match yes {
            Some(label) => {
                self.button(yes_r, &label, Hit::DlgYes, true, true);
                self.button(no_r, &no, Hit::DlgNo, true, false);
            }
            None => self.button(no_r, &no, Hit::DlgNo, true, true),
        }
    }
}

// ───────────────────────────── Образцы данных для снимков ─────────────────────────────

/// Включён ли показатель (строки не из каталога — всегда).
fn unit_on(id: &str) -> bool {
    id.is_empty() || catalog::find(id).map(|u| crate::prefs::unit_enabled(u.id, u.default_on)).unwrap_or(true)
}

/// Строки вкладки «Показатели»: по категориям — заголовок категории, под ним показатели с кнопкой.
fn settings_rows() -> Vec<Check> {
    let mut rows = Vec::new();
    for cat in CATS {
        let units: Vec<_> = catalog::units().iter().filter(|u| u.cat == cat).collect();
        if units.is_empty() {
            continue;
        }
        rows.push(Check {
            detail: format!("Категория «{}»: {}", cat.name(), cat.about()),
            ..chk("settings", &format!("— {} —", crate::i18n::tr(cat.name())), "info", cat.about(), &[])
        });
        for u in units {
            let on = unit_on(u.id);
            let c = chk(
                "settings",
                u.title,
                if on { "ok" } else { "off" },
                u.about,
                &[("unit_toggle", if on { "Не проверять" } else { "Проверять" }, Some(u.id))],
            );
            rows.push(Check { detail: u.about.to_string(), ..c });
        }
    }
    rows
}

fn chk(key: &'static str, title: &str, status: &str, value: &str, fixes: &[(&str, &str, Option<&str>)]) -> Check {
    Check {
        key,
        title: title.into(),
        status: status.into(),
        value: value.into(),
        detail: String::new(),
        fixes: fixes.iter().map(|f| crate::diag::Fix { id: f.0.into(), label: f.1.into(), arg: f.2.map(|a| a.into()) }).collect(),
        unit: "",
        unchecked: false,
    }
}

/// Реплика кота о беде: «Хм… <название> — <значение>. Нажми «<лечение>». И ещё N.» Каждая часть переводится сама и
/// уже готовой вставляется в фразу. Раньше переводилась склеенная фраза целиком, и общий шаблон «{} из {}» разрезал её
/// посреди названия лечения («Нажми «Убрать ключи of истории»») — половина оставалась по-русски.
fn mood_phrase(pre: &str, title: &str, value: &str, fix: Option<&str>, more: usize) -> String {
    use crate::i18n::t;
    let mut s = format!("{} {} — {}.", t(pre), t(title), t(value));
    if let Some(label) = fix {
        s += &format!(" {}.", t(&format!("Нажми «{label}»")));
    }
    if more > 0 {
        s += &format!(" {}.", t(&format!("И ещё {more}")));
    }
    s
}

/// UI_FAKE=ok — всё хорошо, UI_FAKE=fix — с поломками и кнопками «полечить».
pub fn demo_checks(kind: &str) -> Vec<Check> {
    let fix = kind == "fix";
    let v = vec![
        chk("ai", "Серверы Anthropic", "ok", "работают", &[]),
        chk("net", "Подключение", "ok", "через enp7s0", &[]),
        chk("net", "Интернет", "ok", "есть", &[]),
        chk("net", "DNS", "ok", "2 мс", &[]),
        if fix {
            chk("net", "Системный прокси", "bad", "включён, но пустой (сайты не открываются)", &[("proxy_off", "Выключить системный прокси", None)])
        } else {
            chk("net", "Системный прокси", "ok", "выключен (сеть напрямую)", &[])
        },
        chk("net", "VPN (итог)", "ok", "мир видит CA", &[]),
        chk("ai", "Связь с Claude API", "ok", "750 мс", &[]),
        chk("ai", "Связь с claude.ai", "ok", "635 мс", &[]),
        chk("net", "Мой локальный IP", "info", "192.168.1.23", &[]),
        hinted(chk("net", "Мой внешний IP", "info", "203.0.113.47 · CA", &[]), &demo_ip_history()),
        chk("net", "Канал Happ", if fix { "warn" } else { "info" }, "выключен", &[("happ_restart", "Перезапустить Happ", None)]),
        chk("net", "Канал Outline", "info", "выключен", &[("outline_restart", "Перезапустить Outline", None)]),
        chk("gpu", "Видеокарта", "ok", "41°C · загрузка 2% · 1/12 ГБ", &[]),
        chk("sys", "Процессор", "ok", "занят на 1% (32 потока)", &[]),
        chk("sys", "Температура CPU", "ok", "48°C", &[]),
        chk("sys", "Память", "ok", "15% из 92 ГБ", &[]),
        chk("sys", "Диск", "ok", "свободно 2249 ГБ из 2951 ГБ (76%)", &[]),
        chk("sys", "Доступ к репозиториям", "ok", "OK (7 из 7)", &[]),
        if fix {
            let key = "gsettings|org.gnome.desktop.interface|gtk-theme";
            hinted(chk("theme", "Тема окон (GTK)", "warn", "Yaru", &[("theme_restore", "Вернуть как было", Some(key))]), "Сбилось! Было: Yaru-dark")
        } else {
            chk("theme", "Тема окон (GTK)", "ok", "Yaru-dark", &[])
        },
        chk("theme", "Иконки", "ok", "WhiteSur-dark", &[]),
        chk("theme", "Курсор", "ok", "MacTahoe-light", &[]),
        chk("theme", "Тема панели (Shell)", "ok", "Tahoe-Dark", &[]),
        chk("theme", "Док", "ok", "на месте", &[("dock_repair", "Починить док", Some("dash2dock-lite@icedman.github.com"))]),
        chk("theme", "Расширение Vitals", "ok", "работает", &[("ext_restart", "Перезапустить", Some("Vitals@CoreCoding.com"))]),
        if fix {
            hinted(
                chk("theme", "Расширение space-bar", "warn", "выключено", &[("ext_enable", "Включить", Some("space-bar@luchrioh"))]),
                "Было включено, а теперь нет.",
            )
        } else {
            chk("theme", "Расширение space-bar", "ok", "работает", &[("ext_restart", "Перезапустить", Some("space-bar@luchrioh"))])
        },
        hinted(
            chk("theme", "Эталон", "info", "Wed Oct 28 22:32:50 2026", &[("snapshot", "Запомнить текущее как норму", None)]),
            "С этим состоянием сравниваются темы.",
        ),
        // остальное — как в настоящей таблице: те же названия строк и вид значений
        chk("net", "Задержка сети", "ok", "97 мс · джиттер 2 мс", &[]),
        chk("ai", "Claude Code: лимит на 5 ч", "ok", "42% · сброс завтра в 02:30", &[]),
        chk("ai", "Claude Code: лимит на неделю", "ok", "18% · сброс вс 22.11 в 14:00", &[]),
        chk("ai", "Codex: связь с API OpenAI", "ok", "858 мс", &[]),
        chk("ai", "Codex: связь с ChatGPT", "ok", "671 мс", &[]),
        chk("ai", "Codex: серверы", "ok", "всё работает", &[]),
        chk("ai", "Codex: лимит на 5 ч", "ok", "73% · сброс завтра в 00:13", &[]),
        chk("ai", "Codex: лимит на неделю", "ok", "35% · сброс ср 18.11 в 23:02", &[]),
        chk("gpu", "Кто рисует экран", "ok", "NVIDIA GeForce RTX 4070", &[]),
        chk("gpu", "Драйвер NVIDIA", "ok", "595.71.05", &[]),
        chk("dev", "Микрофон", "ok", "100%", &[]),
        chk("dev", "Bluetooth", "ok", "включён", &[]),
        chk("dev", "Раскладка", "ok", "переключение: Alt+Shift", &[]),
        chk("sys", "Системное время", "ok", "точное (+0 с)", &[]),
        chk("sys", "Здоровье дисков", "ok", "в порядке (2)", &[]),
        chk("sys", "Пакеты", "ok", "в порядке", &[]),
        chk("sys", "Упавшие службы", "ok", "нет", &[]),
        chk("sys", "Без перезагрузки", "info", "7 ч 56 мин", &[]),
    ];
    v
}

fn hinted(mut c: Check, hint: &str) -> Check {
    c.detail = hint.to_string();
    c
}

/// Образец истории внешнего адреса (адреса — из диапазонов для документации).
fn demo_ip_history() -> String {
    let now = now_secs();
    let stay = |ip: &str, c: &str, from_h: i64, to_h: i64| crate::iphist::Stay {
        ip: ip.into(),
        country: c.into(),
        from: now - from_h * 3600,
        to: now - to_h * 3600,
    };
    let h = [
        stay("198.51.100.12", "DE", 96, 53),
        stay("203.0.113.47", "CA", 53, 30),
        stay("198.51.100.80", "NL", 30, 29),
        stay("203.0.113.47", "CA", 29, 0),
    ];
    let mut tip = vec!["Example Networks Ltd".to_string()];
    tip.extend(crate::iphist::summary(&h, now));
    tip.join("\n")
}

/// Образец замера скорости (UI_FAKE).
pub fn demo_speed() -> Vec<Check> {
    vec![
        chk("net", "Пинг", "ok", "172 мс · джиттер 15 мс", &[]),
        chk("net", "Скорость ↓ скачивание", "ok", "158 Мбит/с", &[]),
        chk("net", "Скорость ↑ отдача", "ok", "86 Мбит/с", &[]),
    ]
}

pub fn demo_sessions() -> Vec<Session> {
    let now = now_secs() as f64;
    let mk = |id: &str, title: &str, live: bool, st: &str, ago: f64| Session {
        id: id.into(),
        cwd: crate::i18n::tr("~/проекты/аптечка").into_owned(),
        title: crate::i18n::tr(title).into_owned(),
        mtime: now - ago,
        live,
        status: st.into(),
        path: String::new(),
        agent: "claude",
    };
    vec![
        mk("0f1a2b3c-cafe-4cat-b0ba-00000000c0de", "собери окно в стиле XP", true, "busy", 30.0),
        mk("0f3a9c21-77aa-4be1-9d0e-123456789abc", "почини прокси", false, "", 7200.0),
        mk("c2d4e6f8-1111-2222-3333-444455556666", "что с видеокартой", false, "", 86400.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Вкладки свои на каждой системе: «Графика» — только в Linux, кнопки панели и вкладки считаются одинаково.
    #[test]
    fn tabs_per_system() {
        let names: Vec<&str> = (0..N_TABS).map(tab_name).collect();
        assert_eq!(names.contains(&"Графика"), cfg!(target_os = "linux"));
        assert_eq!(names.last(), Some(&"Показатели"));
        assert_eq!(TOOL_ICONS.len(), N_TABS + 3);
        // иконка кнопки — та же, что у вкладки
        for i in 0..N_TABS {
            assert_eq!(TOOL_ICONS[i + 1], tab_icon(i));
        }
        // у каждой вкладки есть хоть одна проверка этой системы
        for cat in CATS {
            assert!(catalog::units().iter().any(|u| u.cat == cat), "пустая вкладка {}", cat.name());
        }
    }

    /// Строка состояния: без сетевого интерфейса ячейки с прочерком нет.
    #[test]
    fn status_cell_skips_missing_iface() {
        let v = status3_parts("Linux 7.0.0", "", (1, 2, 3));
        assert_eq!(v, vec![(0, "Linux 7.0.0".to_string()), (2, "01:02:03".to_string())]);
        let v = status3_parts("macOS 15.1", "en0", (23, 5, 9));
        assert_eq!(v.iter().map(|p| p.0).collect::<Vec<_>>(), vec![0, 1, 2]);
    }

    /// Нажали кнопку починки A, пока кнопка зажата, пришли новые строки с B, отпустили — B не запускается.
    #[test]
    fn refresh_cancels_pressed_fix() {
        let mut u = Ui::new(1, 300, 500);
        u.set_checks(vec![chk("net", "A", "bad", "", &[("a", "A", None)])], false);
        u.ensure_hits();
        let r = u.hit_rect(Hit::Fix(0));
        let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
        u.mouse_down(x, y);
        u.set_checks(vec![chk("net", "B", "bad", "", &[("b", "B", None)])], false);
        let c = u.mouse_up(x, y);
        assert!(!c.iter().any(|c| matches!(c, Cmd::RunFix { id, .. } if id == "b")));
    }

    /// Списки действий строки, как их видит окно, получающее строки через общий файл: первый список — обычные
    /// действия и раскрывающиеся пункты; нажатие на такой пункт открывает рядом его список в несколько колонок.
    /// Всё помещается в окне (и при масштабе ×2), обновление проверок списки не закрывает и начатое нажатие не
    /// отменяет, выбор запускает именно выбранное действие, колесо мыши не крутит таблицу под списком.
    #[test]
    fn row_lists_cascade_fit_the_window_and_take_clicks() {
        let mut fixes: Vec<(String, String, Option<String>)> =
            vec![("menu".into(), "VPN".into(), None), ("proxy_off".into(), "Починить".into(), None), ("more".into(), "Серверы A".into(), None)];
        fixes.extend((0..60).map(|i| ("svc_restart".to_string(), format!("Сервер A{i:02}, страна, Extra"), Some(format!("a{i:02}")))));
        fixes.push(("more".into(), "Серверы B".into(), None));
        fixes.extend((0..45).map(|i| ("svc_restart".to_string(), format!("Сервер B{i:02}"), Some(format!("b{i:02}")))));
        let rows = || {
            let f: Vec<(&str, &str, Option<&str>)> = fixes.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_deref())).collect();
            // через тот же отбор, что проходит строка по дороге в окно
            crate::sched::as_reader_sees(&[chk("net", "VPN", "info", "", &f)])
        };
        assert_eq!(rows()[0].fixes.len(), fixes.len(), "служебные метки и действия должны доходить до окна");
        // что выбрано: действие либо запускается сразу, либо сначала спрашивает подтверждение
        let chosen = |u: &Ui, cmds: &[Cmd]| -> Option<String> {
            cmds.iter()
                .find_map(|c| if let Cmd::RunFix { arg, .. } = c { arg.clone() } else { None })
                .or_else(|| u.st.dialog.as_ref().and_then(|d| d.fix.as_ref()).and_then(|f| f.2.clone()))
        };
        let items = |u: &mut Ui| -> Vec<(Rect, Hit)> {
            u.hits_ok = false;
            u.ensure_hits();
            u.hits.iter().filter(|(_, h)| matches!(h, Hit::FixItem(..))).copied().collect()
        };
        let click = |u: &mut Ui, h: Hit| -> Vec<Cmd> {
            u.hits_ok = false;
            u.ensure_hits();
            let r = u.hit_rect(h);
            assert!(!r.is_empty(), "{h:?} нет на экране");
            u.mouse_down(r.x + 4, r.y + 4);
            u.mouse_up(r.x + 4, r.y + 4)
        };
        for k in [1, 2] {
            let mut u = Ui::new(k, 300, 500);
            u.set_checks(rows(), false);
            click(&mut u, Hit::Fix(0));
            assert_eq!(u.st.popup, Popup::RowFixes(0));
            // первый список: одно действие и два раскрывающихся пункта; серверов в нём нет
            let first: Vec<Hit> = items(&mut u).into_iter().map(|x| x.1).collect();
            assert_eq!(first, [Hit::FixItem(0, 1), Hit::FixItem(0, 2), Hit::FixItem(0, 63)]);
            assert!(click(&mut u, Hit::FixItem(0, 2)).is_empty());
            assert_eq!(u.st.popup, Popup::RowMore(0, 2));
            // пришли новые проверки — оба списка на месте
            u.set_checks(rows(), false);
            assert_eq!(u.st.popup, Popup::RowMore(0, 2));
            let all = items(&mut u);
            assert_eq!(all.len(), 3 + 60, "первый список остаётся, рядом — 60 серверов");
            for (r, h) in &all {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= u.st.w && r.bottom() <= u.st.h,
                    "×{k}: {h:?} за краем окна {}×{}: {} {} {} {}",
                    u.st.w,
                    u.st.h,
                    r.x,
                    r.y,
                    r.w,
                    r.h
                );
                assert!(r.w >= 40 * k && r.h == 24 * k, "×{k}: {h:?} слишком мал: {}×{}", r.w, r.h);
            }
            // пункты второго списка не налезают друг на друга
            let second: Vec<Rect> = all.iter().filter(|(_, h)| matches!(h, Hit::FixItem(_, j) if *j > 2 && *j < 63)).map(|x| x.0).collect();
            for (a, ra) in second.iter().enumerate() {
                for rb in &second[a + 1..] {
                    assert!(ra.intersect(*rb).is_empty(), "×{k}: пункты второго списка перекрываются");
                }
            }
            // колесо мыши при открытом списке таблицу не крутит
            let before = u.st.scroll[0];
            let t = u.st.geo().table;
            u.wheel(t.x + 5, t.y + 5, -3.0);
            assert_eq!(u.st.scroll[0], before);
            // нажали на «Сервер A42», пока кнопка зажата — обновились проверки, отпустили: выбран именно он
            u.hits_ok = false;
            u.ensure_hits();
            let r = u.hit_rect(Hit::FixItem(0, 3 + 42));
            u.mouse_down(r.x + 4, r.y + 4);
            u.set_checks(rows(), false);
            let cmds = u.mouse_up(r.x + 4, r.y + 4);
            assert_eq!(chosen(&u, &cmds).as_deref(), Some("a42"), "×{k}");
            assert_eq!(u.st.popup, Popup::None);
            u.st.dialog = None;
            // второй раскрывающийся пункт: его список — только его серверы; повторное нажатие сворачивает список
            click(&mut u, Hit::Fix(0));
            click(&mut u, Hit::FixItem(0, 63));
            assert_eq!(u.st.popup, Popup::RowMore(0, 63));
            assert_eq!(items(&mut u).len(), 3 + 45);
            click(&mut u, Hit::FixItem(0, 63));
            assert_eq!(u.st.popup, Popup::RowFixes(0));
            // из раскрытого списка можно перейти в соседний и выбрать там
            click(&mut u, Hit::FixItem(0, 2));
            click(&mut u, Hit::FixItem(0, 63));
            let cmds = click(&mut u, Hit::FixItem(0, 64 + 7));
            assert_eq!(chosen(&u, &cmds).as_deref(), Some("b07"), "×{k}");
            u.st.dialog = None;
            // обычное действие первого списка работает и при раскрытом втором
            click(&mut u, Hit::Fix(0));
            click(&mut u, Hit::FixItem(0, 2));
            click(&mut u, Hit::FixItem(0, 1));
            assert_eq!(u.st.popup, Popup::None);
            u.st.dialog = None;
            // строка исчезла — списки закрываются
            click(&mut u, Hit::Fix(0));
            click(&mut u, Hit::FixItem(0, 2));
            u.set_checks(Vec::new(), false);
            assert_eq!(u.st.popup, Popup::None);
        }
    }

    #[test]
    fn row_list_contents() {
        let mut u = Ui::new(1, 300, 500);
        u.set_checks(
            vec![chk("net", "А", "info", "", &[("menu", "М", None), ("a", "A", None), ("more", "X", None), ("b", "B", None), ("more", "Y", None)])],
            false,
        );
        let first: Vec<(usize, bool)> = u.st.first_list(0).into_iter().map(|(i, _, m)| (i, m)).collect();
        assert_eq!(first, [(1, false), (2, true), (4, true)]);
        assert_eq!(u.st.more_list(0, 2), [(3, "B".to_string())]);
        // пустой раскрывающийся пункт, не раскрывающийся пункт, несуществующая строка — пусто, без паники
        assert!(u.st.more_list(0, 4).is_empty() && u.st.more_list(0, 1).is_empty() && u.st.more_list(9, 2).is_empty());
        assert!(u.st.first_list(9).is_empty());
    }

    #[test]
    fn hsv_round_trip_and_known_colours() {
        assert_eq!((hsv_rgb(0.0, 1.0, 1.0), hsv_rgb(120.0, 1.0, 1.0), hsv_rgb(240.0, 1.0, 1.0)), (0xFF0000, 0x00FF00, 0x0000FF));
        assert_eq!((hsv_rgb(77.0, 0.0, 1.0), hsv_rgb(77.0, 1.0, 0.0), hsv_rgb(360.0, 1.0, 1.0)), (0xFFFFFF, 0x000000, 0xFF0000));
        for c in PICK_PRESETS.into_iter().chain([0x123456, 0x000000, 0x010203, 0xFEFDFC]) {
            let (h, s, v) = rgb_hsv(c);
            let back = hsv_rgb(h, s, v);
            // округление — не больше единицы на канал
            for sh in [16, 8, 0] {
                assert!((((c >> sh) & 255) as i32 - ((back >> sh) & 255) as i32).abs() <= 1, "{c:06x} -> {back:06x}");
            }
        }
    }

    /// Действие с аргументом «color?» открывает окно выбора цвета; готовый цвет и «ОК» запускают действие с «rrggbb»,
    /// «Отмена» и Esc ничего не запускают; кольцо и квадрат меняют оттенок, насыщенность и яркость.
    #[test]
    fn colour_picker_runs_the_fix_with_the_chosen_colour() {
        crate::regress_common::with_fake_home("ui_pick", |_| {
            let mut u = Ui::new(1, 900, 700);
            assert!(u.open_fix("my_x", "Цвет", Some("color?".into())).is_empty());
            assert!(u.st.picker.is_some());
            u.hits_ok = false;
            u.ensure_hits();
            // готовый цвет № 5 — розовый
            let r = u.hit_rect(Hit::PickPreset(5));
            assert!(!r.is_empty());
            u.mouse_down(r.x + 3, r.y + 3);
            u.mouse_up(r.x + 3, r.y + 3);
            let g = u.st.pick_geo();
            // кольцо: точка справа от центра — оттенок 0 (красный); квадрат: правый верхний угол — чистый яркий цвет
            let ring_x = g.cx + (g.r_out + g.r_in) / 2;
            u.mouse_down(ring_x, g.cy);
            u.mouse_move(ring_x, g.cy + 1);
            u.mouse_up(ring_x, g.cy + 1);
            u.mouse_down(g.square.right() - 1, g.square.y);
            u.mouse_up(g.square.right() - 1, g.square.y);
            let p = u.st.picker.as_ref().unwrap();
            assert!(p.hue < 3.0 && p.sat > 0.98 && p.val > 0.98 && p.drag == 0, "{} {} {}", p.hue, p.sat, p.val);
            u.hits_ok = false;
            u.ensure_hits();
            let ok = u.hit_rect(Hit::PickOk);
            u.mouse_down(ok.x + 5, ok.y + 5);
            let cmds = u.mouse_up(ok.x + 5, ok.y + 5);
            assert!(u.st.picker.is_none());
            let arg = cmds
                .iter()
                .find_map(|c| if let Cmd::RunFix { id, arg, .. } = c { (id == "my_x").then(|| arg.clone()) } else { None })
                .flatten()
                .unwrap();
            assert!(arg.len() == 6 && arg.starts_with("ff0") && arg.chars().all(|c| c.is_ascii_hexdigit()), "{arg}");
            // отмена ничего не запускает
            u.open_fix("my_x", "Цвет", Some("color?".into()));
            u.key_escape();
            assert!(u.st.picker.is_none());
        });
    }

    /// Строка с несколькими действиями: кнопка-заголовок открывает список, обновление проверок его не закрывает,
    /// нажатие на пункт доходит до пункта (а не считается щелчком мимо списка).
    #[test]
    fn row_actions_list_opens_survives_refresh_and_takes_clicks() {
        let rows = || {
            vec![chk(
                "net",
                "Вентиляторы",
                "info",
                "",
                &[("menu", "Скорость", None), ("my_fans", "Тихо", Some("100")), ("my_fans", "Максимум", Some("255"))],
            )]
        };
        let mut u = Ui::new(1, 600, 500);
        u.set_checks(rows(), false);
        u.ensure_hits();
        let r = u.hit_rect(Hit::Fix(0));
        assert!(!r.is_empty(), "у спокойной строки со списком действий должна быть кнопка");
        let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
        u.mouse_down(x, y);
        u.mouse_up(x, y);
        assert_eq!(u.st.popup, Popup::RowFixes(0));
        // пришёл новый прогон проверок — список остаётся
        u.set_checks(rows(), false);
        assert_eq!(u.st.popup, Popup::RowFixes(0));
        u.hits_ok = false;
        u.ensure_hits();
        let items: Vec<Hit> = u.hits.iter().map(|(_, h)| *h).filter(|h| matches!(h, Hit::FixItem(..))).collect();
        assert_eq!(items, [Hit::FixItem(0, 1), Hit::FixItem(0, 2)]);
        let r = u.hit_rect(Hit::FixItem(0, 2));
        let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
        u.mouse_down(x, y);
        assert_eq!(u.st.pressed, Some(Hit::FixItem(0, 2)), "нажатие на пункт не должно считаться щелчком мимо списка");
        u.mouse_up(x, y);
        assert_eq!(u.st.popup, Popup::None);
        // строка исчезла — список закрывается
        u.st.popup = Popup::RowFixes(0);
        u.set_checks(Vec::new(), false);
        assert_eq!(u.st.popup, Popup::None);
    }

    /// Открыли список «Полечить» и закрыли его щелчком мимо (или Esc): кнопка «Полечить» должна попасть в перерисовку,
    /// иначе она остаётся нарисованной нажатой.
    #[test]
    fn heal_button_redrawn_when_popup_closes() {
        let overlaps = |a: Rect, b: Rect| a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom();
        for close_by_escape in [false, true] {
            let mut u = Ui::new(1, 300, 500);
            u.ensure_hits();
            let heal = u.hit_rect(Hit::Tool(TOOL_HEAL));
            let (x, y) = (heal.x + heal.w / 2, heal.y + heal.h / 2);
            u.mouse_down(x, y);
            u.mouse_up(x, y);
            assert_eq!(u.st.popup, Popup::Heal);
            let _ = u.take_dirty();
            if close_by_escape {
                u.key_escape();
            } else {
                u.close_popup(); // то же, что делает щелчок мимо списка
            }
            assert_eq!(u.st.popup, Popup::None);
            assert!(u.take_dirty().iter().any(|r| overlaps(*r, heal)), "кнопка «Полечить» не перерисована");
        }
    }

    /// «⋯» у реплики кота: открывает список бед (красные раньше жёлтых), щелчок по пункту ведёт на вкладку этой беды.
    /// Реплика при этом никуда не пропадает (раньше там был «×», прятавший кота до следующей проверки).
    #[test]
    fn balloon_more_lists_problems_and_jumps() {
        let mut u = Ui::new(1, 300, 500);
        u.set_checks(vec![chk("net", "Жёлтое", "warn", "", &[]), chk("sys", "Красное", "bad", "", &[]), chk("net", "Хорошее", "ok", "", &[])], false);
        let titles: Vec<String> = u.st.problems().into_iter().map(|p| p.0).collect();
        assert_eq!(titles, ["Красное", "Жёлтое"]);
        // всё — настоящими нажатиями мыши (первый вариант теста звал действие напрямую и не заметил,
        // что нажатие на пункт просто закрывало список)
        let click = |u: &mut Ui, h: Hit| {
            u.ensure_hits();
            let r = u.hit_rect(h);
            assert!(!r.is_empty(), "{h:?} не найден на экране");
            let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
            u.mouse_move(x, y);
            u.mouse_down(x, y);
            u.mouse_up(x, y);
        };
        let net = CATS.iter().position(|c| c.key() == "net").unwrap() as u8;
        u.set_tab(net);
        click(&mut u, Hit::BalloonMore);
        assert_eq!(u.st.popup, Popup::Problems);
        assert!(u.st.balloon_visible());
        click(&mut u, Hit::Problem(0));
        assert_eq!(u.st.popup, Popup::None);
        assert_eq!(CATS.get(u.st.tab as usize).map(|c| c.key()), Some("sys"));
        assert!(u.st.balloon_visible());
        // второй пункт — обратно на «Сеть»; повторное нажатие на «…» при открытом списке закрывает его
        click(&mut u, Hit::BalloonMore);
        click(&mut u, Hit::Problem(1));
        assert_eq!(u.st.tab, net);
        click(&mut u, Hit::BalloonMore);
        click(&mut u, Hit::BalloonMore);
        assert_eq!(u.st.popup, Popup::None);
    }

    /// «Игнорировать»: у беды без починки — кнопка во всю ширину, у беды с починкой — рядом с ней (не внахлёст),
    /// у игнорируемой строки — только «Не игнорировать».
    #[test]
    fn ignore_buttons() {
        let mut u = Ui::new(1, 300, 500);
        u.set_checks(vec![chk("net", "A", "bad", "", &[]), chk("net", "B", "warn", "", &[("b", "B", None)]), chk("net", "C", "ok", "", &[])], false);
        u.ensure_hits();
        let has = |u: &Ui, h: Hit| u.hits.iter().any(|(_, x)| *x == h);
        let (a, b) = (u.hit_rect(Hit::Ignore(0)), u.hit_rect(Hit::Ignore(1)));
        assert!(has(&u, Hit::Ignore(0)) && has(&u, Hit::Ignore(1)) && !has(&u, Hit::Ignore(2)));
        assert!(b.w < a.w && u.hit_rect(Hit::Fix(1)).intersect(b).is_empty());
        u.st.ignored.insert("B".into());
        u.hits_ok = false;
        u.ensure_hits();
        assert!(has(&u, Hit::Ignore(1)) && !has(&u, Hit::Fix(1)));
    }

    /// Новое название сессии (тот же номер) доходит до окна.
    #[test]
    fn session_title_updates() {
        let mut u = Ui::new(1, 300, 500);
        let mut ss = demo_sessions();
        u.set_sessions(ss.clone());
        ss[0].title = "changed".into();
        u.set_sessions(ss);
        assert_eq!(u.st.sessions[0].title, "changed");
    }

    /// Номера элементов специальных возможностей не повторяются.
    #[test]
    fn accessibility_ids_unique() {
        let mut u = Ui::new(1, 300, 500);
        u.set_checks(demo_checks("fix"), false);
        let nodes = u.a11y_nodes();
        let mut seen = std::collections::HashSet::new();
        assert!(nodes.iter().all(|n| seen.insert(n.id)));
    }
}

/// Независимые регрессионные тесты (REGRESSION_TESTS.md).
#[cfg(test)]
#[path = "regress/ui.rs"]
mod regress;
