//! Reusable Vim-style modal editing state machine.
//!
//! The engine is deliberately independent of the renderer, document
//! model, and windowing layer. Hosts translate their key events into
//! [`VimInput`] values, feed them to [`VimEngine::feed`], and execute
//! the emitted [`VimCommand`]s through a target adapter.
//!
//! Registers and the "last change" used by `.` live in the engine so
//! every host (the document editor as well as modal text fields)
//! gets consistent modal behaviour without duplicating parsing logic.

use std::collections::HashMap;

/// Host-independent key code understood by the Vim engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VimKey {
    Char(char),
    Space,
    Enter,
    Esc,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Tab,
    BackTab,
}

/// One translated key event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VimInput {
    pub key: VimKey,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl VimInput {
    pub fn key(key: VimKey) -> Self {
        Self {
            key,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimMode {
    Normal,
    Insert,
    Visual,
    VisualLine,
    Replace,
    OperatorPending,
    CommandLine,
}

impl VimMode {
    /// Short status-bar label (`NORMAL`, `INSERT`, ...).
    pub fn label(self) -> &'static str {
        match self {
            VimMode::Normal => "NORMAL",
            VimMode::Insert => "INSERT",
            VimMode::Visual => "VISUAL",
            VimMode::VisualLine => "V-LINE",
            VimMode::Replace => "REPLACE",
            VimMode::OperatorPending => "NORMAL",
            VimMode::CommandLine => "CMD",
        }
    }

    pub fn is_visual(self) -> bool {
        matches!(self, VimMode::Visual | VimMode::VisualLine)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimOperator {
    Delete,
    Change,
    Yank,
    Upper,
    Lower,
    Indent,
    Outdent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimMotion {
    Left,
    Right,
    Down,
    Up,
    WordForward,
    WordBackward,
    WordEnd,
    BigWordForward,
    BigWordBackward,
    BigWordEnd,
    LineStart,
    FirstNonBlank,
    LineEnd,
    DocStart,
    DocEnd,
    FindChar { ch: char, forward: bool, till: bool },
    RepeatFind { reverse: bool },
    NextLine,
    PrevLine,
    PageDown,
    PageUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimTextObjectKind {
    Word,
    BigWord,
    Quote(char),
    Bracket(char),
    Tag,
    Paragraph,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimTarget {
    Motion(VimMotion),
    TextObject {
        around: bool,
        kind: VimTextObjectKind,
    },
    /// Whole current line (`dd`, `cc`, `yy`, `>>`, ...).
    Line,
    /// From the cursor to the end of the current line (`D`, `C`, `Y`).
    ToBlockEnd,
    /// Current visual selection.
    Selection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertPosition {
    Before,
    After,
    LineStart,
    LineEnd,
    OpenBelow,
    OpenAbove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertMove {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollKind {
    Center,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchDirection {
    Forward,
    Backward,
}

/// One complete command emitted by the parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimCommand {
    Move {
        motion: VimMotion,
        count: usize,
        extend: bool,
    },
    Operator {
        operator: VimOperator,
        target: VimTarget,
        count: usize,
        register: Option<char>,
        /// Visual-line / line motion force used for block selection.
        linewise: bool,
    },
    DeleteChars {
        count: usize,
        backward: bool,
        register: Option<char>,
    },
    ReplaceChar {
        ch: char,
        count: usize,
    },
    EnterInsert(InsertPosition),
    EnterReplaceMode,
    InsertText(String),
    InsertNewline,
    InsertTab,
    InsertOutdent,
    InsertBackspace,
    InsertDelete,
    InsertDeleteWord,
    InsertMove(InsertMove),
    /// Emitted when Insert/Replace leaves back to Normal so the host can
    /// clamp the caret to a valid Normal-mode character position.
    LeaveInsert,
    ReplaceText(char),
    Paste {
        before: bool,
        count: usize,
        register: Option<char>,
        replace_selection: bool,
    },
    Undo,
    Redo,
    Join {
        count: usize,
        with_space: bool,
    },
    ToggleCase {
        count: usize,
    },
    EnterVisual {
        linewise: bool,
    },
    ExitVisual,
    SwapVisualEnds,
    VisualTextObject {
        around: bool,
        kind: VimTextObjectKind,
        count: usize,
        linewise: bool,
    },
    Search {
        query: String,
        direction: SearchDirection,
        count: usize,
    },
    SearchRepeat {
        reverse: bool,
        count: usize,
    },
    SearchWord {
        forward: bool,
        count: usize,
    },
    Ex(String),
    Scroll(ScrollKind),
    /// No-op / unrecognised key while in a modal state (host may beep).
    Beep,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VimOutput {
    pub commands: Vec<VimCommand>,
    /// Inputs to replay for `.` (the host feeds these back through the
    /// engine and executes their commands).
    pub replay: Option<Vec<VimInput>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterValue {
    pub text: String,
    pub linewise: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextObjectPending {
    Inner,
    Around,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindKind {
    Forward,
    Backward,
    TillForward,
    TillBackward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prefix {
    None,
    G,
    Z,
    ReplaceChar,
    Find(FindKind),
    TextObject(TextObjectPending),
    FindOperator(FindKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OperatorPending {
    operator: VimOperator,
    count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandLineKind {
    Ex,
    Search(SearchDirection),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CommandLineState {
    kind: CommandLineKind,
    text: String,
    count: usize,
}

/// Stateful Vim parser. One instance belongs to one editable target.
#[derive(Debug, Clone)]
pub struct VimEngine {
    mode: VimMode,
    count: String,
    operator: Option<OperatorPending>,
    prefix: Prefix,
    register: Option<char>,
    pending_register: bool,
    count_before_operator: usize,
    cmdline: Option<CommandLineState>,
    last_find: Option<(char, bool, bool)>, // char, forward, till
    last_search: Option<(String, SearchDirection)>,
    registers: HashMap<char, RegisterValue>,
    unnamed: Option<RegisterValue>,
    key_buffer: Vec<VimInput>,
    change_prefix: Vec<VimInput>,
    recording_insert: bool,
    last_change: Option<Vec<VimInput>>,
    replaying: bool,
}

impl Default for VimEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VimEngine {
    pub fn new() -> Self {
        Self {
            mode: VimMode::Normal,
            count: String::new(),
            operator: None,
            prefix: Prefix::None,
            register: None,
            pending_register: false,
            count_before_operator: 0,
            cmdline: None,
            last_find: None,
            last_search: None,
            registers: HashMap::new(),
            unnamed: None,
            key_buffer: Vec::new(),
            change_prefix: Vec::new(),
            recording_insert: false,
            last_change: None,
            replaying: false,
        }
    }

    /// Creates an engine in Insert mode (palette-style text fields).
    pub fn new_insert() -> Self {
        let mut engine = Self::new();
        engine.mode = VimMode::Insert;
        engine
    }

    pub fn mode(&self) -> VimMode {
        if self.operator.is_some() && self.mode == VimMode::Normal {
            VimMode::OperatorPending
        } else {
            self.mode
        }
    }

    pub fn set_mode(&mut self, mode: VimMode) {
        self.mode = mode;
        self.clear_pending();
    }

    pub fn clear_pending(&mut self) {
        self.count.clear();
        self.operator = None;
        self.prefix = Prefix::None;
        self.register = None;
        self.pending_register = false;
        self.count_before_operator = 0;
        if self.mode == VimMode::OperatorPending {
            self.mode = VimMode::Normal;
        }
    }

    /// Resets transient pending state (e.g. after a field closes) while
    /// keeping registers and last-change information.
    pub fn reset_transient(&mut self) {
        self.clear_pending();
        self.cmdline = None;
        self.key_buffer.clear();
        self.change_prefix.clear();
        self.recording_insert = false;
        if self.mode == VimMode::CommandLine
            || self.mode == VimMode::Visual
            || self.mode == VimMode::VisualLine
        {
            self.mode = VimMode::Normal;
        }
    }

    pub fn command_line(&self) -> Option<&str> {
        self.cmdline.as_ref().map(|c| c.text.as_str())
    }

    pub fn command_line_prompt(&self) -> Option<&'static str> {
        self.cmdline.as_ref().map(|c| match c.kind {
            CommandLineKind::Ex => ":",
            CommandLineKind::Search(SearchDirection::Forward) => "/",
            CommandLineKind::Search(SearchDirection::Backward) => "?",
        })
    }

    pub fn last_search(&self) -> Option<&(String, SearchDirection)> {
        self.last_search.as_ref()
    }

    pub fn set_last_search(&mut self, query: String, direction: SearchDirection) {
        self.last_search = Some((query, direction));
    }

    pub fn store_register(&mut self, name: Option<char>, text: String, linewise: bool) {
        let value = RegisterValue { text, linewise };
        match name {
            None | Some('"') | Some('0') => {
                self.unnamed = Some(value.clone());
                if name == Some('0') || name.is_none() || name == Some('"') {
                    self.registers.insert('0', value);
                }
            }
            Some('_') => {}
            Some(c) if c.is_ascii_lowercase() => {
                self.unnamed = Some(value.clone());
                self.registers.insert(c, value);
            }
            Some(c) if c.is_ascii_uppercase() => {
                let lower = c.to_ascii_lowercase();
                let mut appended =
                    self.registers
                        .get(&lower)
                        .cloned()
                        .unwrap_or_else(|| RegisterValue {
                            text: String::new(),
                            linewise,
                        });
                appended.text.push_str(&value.text);
                appended.linewise = linewise;
                self.unnamed = Some(appended.clone());
                self.registers.insert(lower, appended);
            }
            Some(c) => {
                self.unnamed = Some(value.clone());
                self.registers.insert(c, value);
            }
        }
    }

    pub fn register(&self, name: Option<char>) -> Option<&RegisterValue> {
        match name {
            None | Some('"') => self.unnamed.as_ref(),
            Some('0') => self.registers.get(&'0'),
            Some('_') => None,
            Some(c) => self
                .registers
                .get(&c.to_ascii_lowercase())
                .or(self.unnamed.as_ref()),
        }
    }

    /// Feeds one translated key. Returns commands to execute immediately.
    pub fn feed(&mut self, input: VimInput) -> VimOutput {
        self.feed_inner(input, false)
    }

    /// Feeds inputs captured for `.` repeat.
    pub fn feed_replay(&mut self, inputs: &[VimInput], out: &mut VimOutput) {
        for input in inputs {
            let step = self.feed_inner(input.clone(), true);
            out.commands.extend(step.commands);
            if let Some(nested) = step.replay {
                // Defensive bound: replay of a replay is not expected for
                // recorded changes (a `.` is never recorded as a change),
                // but guard against malformed host input.
                let _ = nested;
            }
        }
    }

    fn feed_inner(&mut self, input: VimInput, replaying: bool) -> VimOutput {
        self.replaying = replaying;
        let out = match self.mode {
            VimMode::Insert => self.feed_insert(input),
            VimMode::Replace => self.feed_replace(input),
            VimMode::CommandLine => self.feed_command_line(input),
            VimMode::Normal | VimMode::OperatorPending | VimMode::Visual | VimMode::VisualLine => {
                self.feed_modal(input)
            }
        };
        self.replaying = false;
        out
    }

    fn feed_insert(&mut self, input: VimInput) -> VimOutput {
        let mut out = VimOutput::default();
        if self.recording_insert && !self.replaying {
            self.change_prefix.push(input.clone());
        }
        match input.key {
            VimKey::Esc => {
                self.mode = VimMode::Normal;
                self.clear_pending();
                out.commands.push(VimCommand::LeaveInsert);
                if self.recording_insert {
                    if !self.replaying
                        && let Some(log) = self.take_change_log()
                    {
                        self.last_change = Some(log);
                    }
                    self.recording_insert = false;
                    self.change_prefix.clear();
                }
            }
            VimKey::Char(c) => out.commands.push(VimCommand::InsertText(c.to_string())),
            VimKey::Space => out.commands.push(VimCommand::InsertText(" ".to_string())),
            VimKey::Enter => out.commands.push(VimCommand::InsertNewline),
            VimKey::Tab => out.commands.push(VimCommand::InsertTab),
            VimKey::BackTab => out.commands.push(VimCommand::InsertOutdent),
            VimKey::Backspace => {
                if input.ctrl {
                    out.commands.push(VimCommand::InsertDeleteWord);
                } else {
                    out.commands.push(VimCommand::InsertBackspace);
                }
            }
            VimKey::Delete => out.commands.push(VimCommand::InsertDelete),
            VimKey::Left => out.commands.push(VimCommand::InsertMove(InsertMove::Left)),
            VimKey::Right => out.commands.push(VimCommand::InsertMove(InsertMove::Right)),
            VimKey::Up => out.commands.push(VimCommand::InsertMove(InsertMove::Up)),
            VimKey::Down => out.commands.push(VimCommand::InsertMove(InsertMove::Down)),
            VimKey::Home => out.commands.push(VimCommand::InsertMove(InsertMove::Home)),
            VimKey::End => out.commands.push(VimCommand::InsertMove(InsertMove::End)),
            VimKey::PageUp | VimKey::PageDown => {
                out.commands
                    .push(VimCommand::InsertMove(if input.key == VimKey::PageUp {
                        InsertMove::Up
                    } else {
                        InsertMove::Down
                    }));
            }
        }
        out
    }

    fn take_change_log(&mut self) -> Option<Vec<VimInput>> {
        if self.change_prefix.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.change_prefix))
    }

    fn feed_replace(&mut self, input: VimInput) -> VimOutput {
        let mut out = VimOutput::default();
        if self.recording_insert && !self.replaying {
            self.change_prefix.push(input.clone());
        }
        match input.key {
            VimKey::Esc => {
                self.mode = VimMode::Normal;
                self.clear_pending();
                out.commands.push(VimCommand::LeaveInsert);
                if self.recording_insert {
                    if !self.replaying
                        && let Some(log) = self.take_change_log()
                    {
                        self.last_change = Some(log);
                    }
                    self.recording_insert = false;
                    self.change_prefix.clear();
                }
            }
            VimKey::Char(c) => out.commands.push(VimCommand::ReplaceText(c)),
            VimKey::Space => out.commands.push(VimCommand::ReplaceText(' ')),
            VimKey::Enter => out.commands.push(VimCommand::InsertNewline),
            VimKey::Backspace => out.commands.push(VimCommand::InsertBackspace),
            VimKey::Delete => out.commands.push(VimCommand::InsertDelete),
            VimKey::Left => out.commands.push(VimCommand::InsertMove(InsertMove::Left)),
            VimKey::Right => out.commands.push(VimCommand::InsertMove(InsertMove::Right)),
            VimKey::Up => out.commands.push(VimCommand::InsertMove(InsertMove::Up)),
            VimKey::Down => out.commands.push(VimCommand::InsertMove(InsertMove::Down)),
            VimKey::Home => out.commands.push(VimCommand::InsertMove(InsertMove::Home)),
            VimKey::End => out.commands.push(VimCommand::InsertMove(InsertMove::End)),
            _ => {}
        }
        out
    }

    fn feed_command_line(&mut self, input: VimInput) -> VimOutput {
        let mut out = VimOutput::default();
        let Some(mut line) = self.cmdline.take() else {
            self.mode = VimMode::Normal;
            return out;
        };
        match input.key {
            VimKey::Esc => {
                self.mode = VimMode::Normal;
                self.clear_pending();
                self.key_buffer.clear();
            }
            VimKey::Enter => {
                let text = std::mem::take(&mut line.text);
                self.mode = VimMode::Normal;
                self.clear_pending();
                self.key_buffer.clear();
                match line.kind {
                    CommandLineKind::Ex => {
                        if let Some(query) = text.strip_prefix('/') {
                            // `:/pat` shortcut for search.
                            let query = query.to_string();
                            self.last_search = Some((query.clone(), SearchDirection::Forward));
                            out.commands.push(VimCommand::Search {
                                query,
                                direction: SearchDirection::Forward,
                                count: line.count.max(1),
                            });
                        } else if let Some(query) = text.strip_prefix('?') {
                            let query = query.to_string();
                            self.last_search = Some((query.clone(), SearchDirection::Backward));
                            out.commands.push(VimCommand::Search {
                                query,
                                direction: SearchDirection::Backward,
                                count: line.count.max(1),
                            });
                        } else {
                            out.commands.push(VimCommand::Ex(text));
                        }
                    }
                    CommandLineKind::Search(direction) => {
                        if !text.is_empty() {
                            self.last_search = Some((text.clone(), direction));
                        }
                        let query = if text.is_empty() {
                            self.last_search
                                .as_ref()
                                .map(|(q, _)| q.clone())
                                .unwrap_or_default()
                        } else {
                            text
                        };
                        if !query.is_empty() {
                            out.commands.push(VimCommand::Search {
                                query,
                                direction,
                                count: line.count.max(1),
                            });
                        }
                    }
                }
            }
            VimKey::Backspace => {
                if line.text.pop().is_some() {
                    self.cmdline = Some(line);
                } else {
                    // Backspace on an empty command line cancels it.
                    self.mode = VimMode::Normal;
                    self.clear_pending();
                    self.key_buffer.clear();
                }
            }
            VimKey::Space => {
                line.text.push(' ');
                self.cmdline = Some(line);
            }
            VimKey::Char(c) => {
                line.text.push(c);
                self.cmdline = Some(line);
            }
            _ => {
                self.cmdline = Some(line);
            }
        }
        out
    }

    fn log_input(&mut self, input: &VimInput) {
        if !self.replaying {
            self.key_buffer.push(input.clone());
        }
    }

    fn effective_count(&self) -> usize {
        if self.count.is_empty() {
            1
        } else {
            self.count.parse::<usize>().unwrap_or(1).max(1)
        }
    }

    fn take_count(&mut self) -> usize {
        let n = self.effective_count();
        self.count.clear();
        n
    }

    fn feed_modal(&mut self, input: VimInput) -> VimOutput {
        let mut out = VimOutput::default();
        self.log_input(&input);

        // Esc always cancels pending state first.
        if input.key == VimKey::Esc {
            self.count.clear();
            self.prefix = Prefix::None;
            self.operator = None;
            self.count_before_operator = 0;
            self.register = None;
            self.pending_register = false;
            self.key_buffer.clear();
            if self.mode.is_visual() {
                self.mode = VimMode::Normal;
                out.commands.push(VimCommand::ExitVisual);
            } else if self.mode == VimMode::OperatorPending {
                self.mode = VimMode::Normal;
            }
            return out;
        }

        // Register prefix: `"a` selects the register for the next command.
        if self.pending_register {
            self.pending_register = false;
            match input.key {
                VimKey::Char(c) => {
                    self.register = if c == '"' { None } else { Some(c) };
                    return out;
                }
                _ => {
                    self.key_buffer.clear();
                    return out;
                }
            }
        }
        if input.key == VimKey::Char('"')
            && self.mode != VimMode::OperatorPending
            && self.prefix == Prefix::None
        {
            self.pending_register = true;
            return out;
        }

        // Counts (digits before an operator/motion). `0` is a motion
        // unless a count is already being accumulated.
        if self.prefix == Prefix::None
            && let VimKey::Char(c) = input.key
        {
            if c.is_ascii_digit() && (c != '0' || !self.count.is_empty()) {
                self.count.push(c);
                return out;
            }
        }

        match self.prefix {
            Prefix::G => {
                self.prefix = Prefix::None;
                let motion = match input.key {
                    VimKey::Char('g') => Some(VimMotion::DocStart),
                    VimKey::Char('j') => Some(VimMotion::Down),
                    VimKey::Char('k') => Some(VimMotion::Up),
                    VimKey::Char('e') => Some(VimMotion::WordEnd),
                    VimKey::Char('E') => Some(VimMotion::BigWordEnd),
                    VimKey::Char('_') => Some(VimMotion::LineEnd),
                    _ => None,
                };
                if let Some(motion) = motion {
                    self.resolve_motion(motion, &mut out);
                } else {
                    self.cancel_modal();
                }
                return out;
            }
            Prefix::Z => {
                self.prefix = Prefix::None;
                let kind = match input.key {
                    VimKey::Char('z') => Some(ScrollKind::Center),
                    VimKey::Char('t') => Some(ScrollKind::Top),
                    VimKey::Char('b') => Some(ScrollKind::Bottom),
                    _ => None,
                };
                if let Some(kind) = kind {
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::Scroll(kind));
                } else {
                    self.key_buffer.clear();
                }
                return out;
            }
            Prefix::ReplaceChar => {
                self.prefix = Prefix::None;
                if let VimKey::Char(ch) = input.key {
                    let count = self.take_count();
                    self.note_change(&mut out);
                    out.commands.push(VimCommand::ReplaceChar { ch, count });
                } else if input.key == VimKey::Space {
                    let count = self.take_count();
                    self.note_change(&mut out);
                    out.commands
                        .push(VimCommand::ReplaceChar { ch: ' ', count });
                } else {
                    self.cancel_modal();
                }
                return out;
            }
            Prefix::Find(find) => {
                let ch = match input.key {
                    VimKey::Char(c) => Some(c),
                    VimKey::Space => Some(' '),
                    _ => None,
                };
                self.prefix = Prefix::None;
                let Some(ch) = ch else {
                    self.cancel_modal();
                    return out;
                };
                let (forward, till) = match find {
                    FindKind::Forward => (true, false),
                    FindKind::Backward => (false, false),
                    FindKind::TillForward => (true, true),
                    FindKind::TillBackward => (false, true),
                };
                self.last_find = Some((ch, forward, till));
                let motion = VimMotion::FindChar { ch, forward, till };
                self.resolve_motion(motion, &mut out);
                return out;
            }
            Prefix::FindOperator(find) => {
                let ch = match input.key {
                    VimKey::Char(c) => Some(c),
                    VimKey::Space => Some(' '),
                    _ => None,
                };
                self.prefix = Prefix::None;
                let Some(ch) = ch else {
                    self.cancel_modal();
                    return out;
                };
                let (forward, till) = match find {
                    FindKind::Forward => (true, false),
                    FindKind::Backward => (false, false),
                    FindKind::TillForward => (true, true),
                    FindKind::TillBackward => (false, true),
                };
                self.last_find = Some((ch, forward, till));
                let motion = VimMotion::FindChar { ch, forward, till };
                self.resolve_motion(motion, &mut out);
                return out;
            }
            Prefix::TextObject(which) => {
                // Text objects may be repeated as a count (`viw`, `di2w`).
                let kind_ch = match input.key {
                    VimKey::Char(c) if c.is_ascii_digit() => {
                        // Counts inside text-object prefix are uncommon;
                        // keep waiting while accumulating.
                        self.count.push(c);
                        self.prefix = Prefix::TextObject(which);
                        return out;
                    }
                    VimKey::Char(c) => Some(c),
                    _ => None,
                };
                self.prefix = Prefix::None;
                let Some(c) = kind_ch else {
                    self.cancel_modal();
                    return out;
                };
                let around = matches!(which, TextObjectPending::Around);
                let Some(kind) = parse_text_object(c) else {
                    self.cancel_modal();
                    return out;
                };
                if self.mode.is_visual() {
                    let count = self.take_count();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::VisualTextObject {
                        around,
                        kind,
                        count,
                        linewise: self.mode == VimMode::VisualLine,
                    });
                } else if let Some(op) = self.operator.take() {
                    let motion_count = self.take_count().max(1);
                    let count = op.count.saturating_mul(motion_count);
                    self.resolve_operator(
                        op.operator,
                        VimTarget::TextObject { around, kind },
                        count,
                        false,
                        &mut out,
                    );
                } else {
                    self.cancel_modal();
                }
                return out;
            }
            Prefix::None => {}
        }

        // Operator pending mode: parse target.
        if let Some(op) = self.operator {
            if let VimKey::Char(c) = input.key {
                // Doubled operator -> whole-line target.
                if char_is_operator(c, op.operator) {
                    self.operator = None;
                    let motion_count = self.take_count();
                    let count = op.count.saturating_mul(motion_count);
                    self.resolve_operator(op.operator, VimTarget::Line, count, true, &mut out);
                    return out;
                }
                match c {
                    'i' => {
                        self.prefix = Prefix::TextObject(TextObjectPending::Inner);
                        return out;
                    }
                    'a' => {
                        self.prefix = Prefix::TextObject(TextObjectPending::Around);
                        return out;
                    }
                    'g' => {
                        self.prefix = Prefix::G;
                        return out;
                    }
                    'f' => {
                        self.prefix = Prefix::FindOperator(FindKind::Forward);
                        return out;
                    }
                    'F' => {
                        self.prefix = Prefix::FindOperator(FindKind::Backward);
                        return out;
                    }
                    't' => {
                        self.prefix = Prefix::FindOperator(FindKind::TillForward);
                        return out;
                    }
                    'T' => {
                        self.prefix = Prefix::FindOperator(FindKind::TillBackward);
                        return out;
                    }
                    _ => {}
                }
            }
            if let Some(motion) = parse_motion_key(input.key) {
                self.resolve_motion(motion, &mut out);
            } else if input.key == VimKey::Char(';') {
                self.resolve_motion(VimMotion::RepeatFind { reverse: false }, &mut out);
            } else if input.key == VimKey::Char(',') {
                self.resolve_motion(VimMotion::RepeatFind { reverse: true }, &mut out);
            } else {
                self.cancel_modal();
            }
            return out;
        }

        // Visual mode-specific commands.
        if self.mode.is_visual() {
            match input.key {
                VimKey::Char('v') => {
                    if self.mode == VimMode::Visual {
                        self.mode = VimMode::Normal;
                        self.key_buffer.clear();
                        self.take_count();
                        out.commands.push(VimCommand::ExitVisual);
                    } else {
                        self.mode = VimMode::Visual;
                        self.key_buffer.clear();
                        self.take_count();
                        out.commands
                            .push(VimCommand::EnterVisual { linewise: false });
                    }
                    return out;
                }
                VimKey::Char('V') => {
                    if self.mode == VimMode::VisualLine {
                        self.mode = VimMode::Normal;
                        self.key_buffer.clear();
                        self.take_count();
                        out.commands.push(VimCommand::ExitVisual);
                    } else {
                        self.mode = VimMode::VisualLine;
                        self.key_buffer.clear();
                        self.take_count();
                        out.commands
                            .push(VimCommand::EnterVisual { linewise: true });
                    }
                    return out;
                }
                VimKey::Char('o') => {
                    self.take_count();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::SwapVisualEnds);
                    return out;
                }
                VimKey::Char('i') | VimKey::Char('a') => {
                    let around = matches!(input.key, VimKey::Char('a'));
                    self.prefix = Prefix::TextObject(if around {
                        TextObjectPending::Around
                    } else {
                        TextObjectPending::Inner
                    });
                    return out;
                }
                VimKey::Char(c)
                    if matches!(
                        c,
                        'd' | 'c' | 'y' | 'x' | 's' | '>' | '<' | '~' | 'u' | 'U' | 'p' | 'P'
                    ) =>
                {
                    let count = self.take_count();
                    let register = self.register.take();
                    let op = match c {
                        'd' | 'x' => VimOperator::Delete,
                        'c' | 's' => VimOperator::Change,
                        'y' => VimOperator::Yank,
                        '>' => VimOperator::Indent,
                        '<' => VimOperator::Outdent,
                        '~' | 'u' => VimOperator::Lower,
                        'U' => VimOperator::Upper,
                        'p' | 'P' => VimOperator::Change, // handled below
                        _ => unreachable!(),
                    };
                    if c == 'p' || c == 'P' {
                        self.mode = VimMode::Normal;
                        self.key_buffer.clear();
                        out.commands.push(VimCommand::Paste {
                            before: c == 'P',
                            count,
                            register,
                            replace_selection: true,
                        });
                        return out;
                    }
                    let visual_linewise = self.mode == VimMode::VisualLine;
                    self.mode = VimMode::Normal;
                    self.resolve_operator(
                        op,
                        VimTarget::Selection,
                        count,
                        visual_linewise,
                        &mut out,
                    );
                    return out;
                }
                VimKey::Char('g') => {
                    self.prefix = Prefix::G;
                    return out;
                }
                VimKey::Char('z') => {
                    self.prefix = Prefix::Z;
                    return out;
                }
                _ => {}
            }
            if let Some(motion) = parse_motion_key(input.key) {
                self.resolve_motion(motion, &mut out);
                return out;
            }
            if input.key == VimKey::Char(';') {
                self.resolve_motion(VimMotion::RepeatFind { reverse: false }, &mut out);
                return out;
            }
            if input.key == VimKey::Char(',') {
                self.resolve_motion(VimMotion::RepeatFind { reverse: true }, &mut out);
                return out;
            }
            if input.key == VimKey::Char(':') {
                self.enter_command_line(CommandLineKind::Ex, true);
                return out;
            }
            // Unrecognised keys cancel visual mode like Vim's <Esc>.
            self.mode = VimMode::Normal;
            self.key_buffer.clear();
            out.commands.push(VimCommand::ExitVisual);
            return out;
        }

        // Normal mode.
        match input.key {
            VimKey::Char(c) if input.ctrl => {
                match c.to_ascii_lowercase() {
                    'r' => {
                        // Ctrl-R redo.
                        self.take_count();
                        self.key_buffer.clear();
                        out.commands.push(VimCommand::Redo);
                    }
                    _ => {
                        self.cancel_modal();
                        out.commands.push(VimCommand::Beep);
                    }
                }
            }
            VimKey::Char(c) => match c {
                'h' => self.resolve_motion_direct(VimMotion::Left, &mut out),
                'j' => self.resolve_motion_direct(VimMotion::Down, &mut out),
                'k' => self.resolve_motion_direct(VimMotion::Up, &mut out),
                'l' => self.resolve_motion_direct(VimMotion::Right, &mut out),
                'w' => self.resolve_motion_direct(VimMotion::WordForward, &mut out),
                'W' => self.resolve_motion_direct(VimMotion::BigWordForward, &mut out),
                'b' => self.resolve_motion_direct(VimMotion::WordBackward, &mut out),
                'B' => self.resolve_motion_direct(VimMotion::BigWordBackward, &mut out),
                'e' => self.resolve_motion_direct(VimMotion::WordEnd, &mut out),
                'E' => self.resolve_motion_direct(VimMotion::BigWordEnd, &mut out),
                '0' => self.resolve_motion_direct(VimMotion::LineStart, &mut out),
                '^' => self.resolve_motion_direct(VimMotion::FirstNonBlank, &mut out),
                '$' => self.resolve_motion_direct(VimMotion::LineEnd, &mut out),
                'G' => self.resolve_motion_direct(VimMotion::DocEnd, &mut out),
                ';' => {
                    self.resolve_motion_direct(VimMotion::RepeatFind { reverse: false }, &mut out)
                }
                ',' => {
                    self.resolve_motion_direct(VimMotion::RepeatFind { reverse: true }, &mut out)
                }
                '+' => self.resolve_motion_direct(VimMotion::NextLine, &mut out),
                '-' | '_' => self.resolve_motion_direct(VimMotion::PrevLine, &mut out),
                'g' => self.prefix = Prefix::G,
                'z' => self.prefix = Prefix::Z,
                'f' => self.prefix = Prefix::Find(FindKind::Forward),
                'F' => self.prefix = Prefix::Find(FindKind::Backward),
                't' => self.prefix = Prefix::Find(FindKind::TillForward),
                'T' => self.prefix = Prefix::Find(FindKind::TillBackward),
                'r' => self.prefix = Prefix::ReplaceChar,
                'R' => {
                    self.mode = VimMode::Replace;
                    self.start_insert_log(&mut out);
                    out.commands.push(VimCommand::EnterReplaceMode);
                }
                'i' => self.enter_insert(InsertPosition::Before, &mut out),
                'a' => self.enter_insert(InsertPosition::After, &mut out),
                'I' => self.enter_insert(InsertPosition::LineStart, &mut out),
                'A' => self.enter_insert(InsertPosition::LineEnd, &mut out),
                'o' => self.enter_insert(InsertPosition::OpenBelow, &mut out),
                'O' => self.enter_insert(InsertPosition::OpenAbove, &mut out),
                's' => {
                    let op = VimOperator::Change;
                    let count = self.take_count();
                    let reg = self.register.take();
                    self.mode = VimMode::Insert;
                    self.start_insert_log(&mut out);
                    out.commands.push(VimCommand::Operator {
                        operator: op,
                        target: VimTarget::Motion(VimMotion::Right),
                        count,
                        register: reg,
                        linewise: false,
                    });
                }
                'S' => {
                    let count = self.take_count();
                    let reg = self.register.take();
                    self.mode = VimMode::Insert;
                    self.start_insert_log(&mut out);
                    out.commands.push(VimCommand::Operator {
                        operator: VimOperator::Change,
                        target: VimTarget::Line,
                        count,
                        register: reg,
                        linewise: true,
                    });
                }
                'C' => {
                    let count = self.take_count();
                    let reg = self.register.take();
                    self.mode = VimMode::Insert;
                    self.start_insert_log(&mut out);
                    out.commands.push(VimCommand::Operator {
                        operator: VimOperator::Change,
                        target: VimTarget::ToBlockEnd,
                        count,
                        register: reg,
                        linewise: false,
                    });
                }
                'D' => {
                    let count = self.take_count();
                    let reg = self.register.take();
                    self.note_change(&mut out);
                    out.commands.push(VimCommand::Operator {
                        operator: VimOperator::Delete,
                        target: VimTarget::ToBlockEnd,
                        count,
                        register: reg,
                        linewise: false,
                    });
                }
                'Y' => {
                    let count = self.take_count();
                    let reg = self.register.take();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::Operator {
                        operator: VimOperator::Yank,
                        target: VimTarget::Line,
                        count,
                        register: reg,
                        linewise: true,
                    });
                }
                'd' | 'c' | 'y' | '>' | '<' => {
                    let operator = match c {
                        'd' => VimOperator::Delete,
                        'c' => VimOperator::Change,
                        'y' => VimOperator::Yank,
                        '>' => VimOperator::Indent,
                        '<' => VimOperator::Outdent,
                        _ => unreachable!(),
                    };
                    let count = self.count_before_operator.max(1);
                    let op_count = if self.count.is_empty() {
                        self.take_count()
                    } else {
                        let c = self.take_count();
                        self.count_before_operator = c;
                        c
                    };
                    self.operator = Some(OperatorPending {
                        operator,
                        count: if self.count_before_operator > 0 {
                            self.count_before_operator
                        } else {
                            op_count
                        },
                    });
                    let _ = count;
                    self.mode = VimMode::Normal; // mode() reports OperatorPending via operator
                }
                'x' => {
                    let count = self.take_count();
                    let register = self.register.take();
                    self.note_change(&mut out);
                    out.commands.push(VimCommand::DeleteChars {
                        count,
                        backward: false,
                        register,
                    });
                }
                'X' => {
                    let count = self.take_count();
                    let register = self.register.take();
                    self.note_change(&mut out);
                    out.commands.push(VimCommand::DeleteChars {
                        count,
                        backward: true,
                        register,
                    });
                }
                '~' => {
                    let count = self.take_count();
                    self.note_change(&mut out);
                    out.commands.push(VimCommand::ToggleCase { count });
                }
                'J' => {
                    let count = self.take_count();
                    self.note_change(&mut out);
                    out.commands.push(VimCommand::Join {
                        count,
                        with_space: true,
                    });
                }
                'p' | 'P' => {
                    let count = self.take_count();
                    let register = self.register.take();
                    self.note_change(&mut out);
                    out.commands.push(VimCommand::Paste {
                        before: c == 'P',
                        count,
                        register,
                        replace_selection: false,
                    });
                }
                'u' => {
                    self.take_count();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::Undo);
                }
                'v' => {
                    self.mode = VimMode::Visual;
                    self.key_buffer.clear();
                    self.take_count();
                    out.commands
                        .push(VimCommand::EnterVisual { linewise: false });
                }
                'V' => {
                    self.mode = VimMode::VisualLine;
                    self.key_buffer.clear();
                    self.take_count();
                    out.commands
                        .push(VimCommand::EnterVisual { linewise: true });
                }
                ':' => self.enter_command_line(CommandLineKind::Ex, false),
                '/' => self
                    .enter_command_line(CommandLineKind::Search(SearchDirection::Forward), false),
                '?' => self
                    .enter_command_line(CommandLineKind::Search(SearchDirection::Backward), false),
                'n' => {
                    let count = self.take_count();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::SearchRepeat {
                        reverse: false,
                        count,
                    });
                }
                'N' => {
                    let count = self.take_count();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::SearchRepeat {
                        reverse: true,
                        count,
                    });
                }
                '*' => {
                    let count = self.take_count();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::SearchWord {
                        forward: true,
                        count,
                    });
                }
                '#' => {
                    let count = self.take_count();
                    self.key_buffer.clear();
                    out.commands.push(VimCommand::SearchWord {
                        forward: false,
                        count,
                    });
                }
                '.' => {
                    self.take_count();
                    self.key_buffer.clear();
                    out.replay = self.last_change.clone();
                    if out.replay.is_none() {
                        out.commands.push(VimCommand::Beep);
                    }
                }
                _ => {
                    self.cancel_modal();
                    out.commands.push(VimCommand::Beep);
                }
            },
            VimKey::Left => self.resolve_motion_direct(VimMotion::Left, &mut out),
            VimKey::Right => self.resolve_motion_direct(VimMotion::Right, &mut out),
            VimKey::Down => self.resolve_motion_direct(VimMotion::Down, &mut out),
            VimKey::Up => self.resolve_motion_direct(VimMotion::Up, &mut out),
            VimKey::Home => self.resolve_motion_direct(VimMotion::LineStart, &mut out),
            VimKey::End => self.resolve_motion_direct(VimMotion::LineEnd, &mut out),
            VimKey::PageDown => self.resolve_motion_direct(VimMotion::PageDown, &mut out),
            VimKey::PageUp => self.resolve_motion_direct(VimMotion::PageUp, &mut out),
            VimKey::Enter => self.resolve_motion_direct(VimMotion::NextLine, &mut out),
            VimKey::Backspace => self.resolve_motion_direct(VimMotion::Left, &mut out),
            VimKey::Space => self.resolve_motion_direct(VimMotion::Right, &mut out),
            _ => {
                self.cancel_modal();
                out.commands.push(VimCommand::Beep);
            }
        }
        out
    }

    fn enter_command_line(&mut self, kind: CommandLineKind, visual: bool) {
        let count = self.take_count();
        self.cmdline = Some(CommandLineState {
            kind,
            text: String::new(),
            count,
        });
        self.mode = VimMode::CommandLine;
        let _ = visual;
    }

    fn enter_insert(&mut self, position: InsertPosition, out: &mut VimOutput) {
        self.mode = VimMode::Insert;
        self.start_insert_log(out);
        out.commands.push(VimCommand::EnterInsert(position));
    }

    fn start_insert_log(&mut self, _out: &mut VimOutput) {
        if self.replaying {
            self.recording_insert = true;
            self.change_prefix.clear();
            return;
        }
        self.change_prefix = std::mem::take(&mut self.key_buffer);
        self.recording_insert = true;
    }

    fn note_change(&mut self, _out: &mut VimOutput) {
        if let Some(log) = self.take_change_log() {
            self.last_change = Some(log);
        }
    }

    fn resolve_motion_direct(&mut self, motion: VimMotion, out: &mut VimOutput) {
        // A direct motion in Normal/Visual mode has no pending operator.
        let was_visual = self.mode.is_visual();
        if !was_visual && self.operator.is_none() {
            let count = self.take_count();
            self.register = None;
            self.key_buffer.clear();
            out.commands.push(VimCommand::Move {
                motion,
                count,
                extend: false,
            });
            return;
        }
        self.resolve_motion(motion, out);
    }

    fn resolve_motion(&mut self, motion: VimMotion, out: &mut VimOutput) {
        if let Some(op) = self.operator.take() {
            let motion_count = self.take_count();
            let count = op.count.saturating_mul(motion_count);
            let linewise = motion_is_linewise(motion);
            self.resolve_operator(op.operator, VimTarget::Motion(motion), count, linewise, out);
            return;
        }
        let count = self.take_count();
        let extend = self.mode.is_visual();
        let register = self.register.take();
        let _ = register;
        if !extend {
            self.key_buffer.clear();
        }
        out.commands.push(VimCommand::Move {
            motion,
            count,
            extend,
        });
    }

    fn resolve_operator(
        &mut self,
        operator: VimOperator,
        target: VimTarget,
        count: usize,
        linewise: bool,
        out: &mut VimOutput,
    ) {
        let register = self.register.take();
        let target_is_line = matches!(target, VimTarget::Line);
        let linewise = linewise || target_is_line;
        if operator == VimOperator::Change {
            self.mode = VimMode::Insert;
            self.start_insert_log(out);
        } else if self.mode.is_visual() {
            self.mode = VimMode::Normal;
        }
        if !matches!(operator, VimOperator::Yank)
            && !(operator == VimOperator::Change && !self.replaying)
        {
            // Change is recorded across the following insert session.
        }
        if !self.replaying {
            if operator == VimOperator::Yank {
                self.key_buffer.clear();
            } else if operator != VimOperator::Change {
                self.note_change(out);
            }
        } else {
            self.key_buffer.clear();
        }
        self.count.clear();
        self.operator = None;
        self.prefix = Prefix::None;
        self.count_before_operator = 0;
        out.commands.push(VimCommand::Operator {
            operator,
            target,
            count: count.max(1),
            register,
            linewise,
        });
    }

    fn cancel_modal(&mut self) {
        self.count.clear();
        self.operator = None;
        self.prefix = Prefix::None;
        self.register = None;
        self.pending_register = false;
        self.count_before_operator = 0;
        self.key_buffer.clear();
        if self.mode == VimMode::OperatorPending {
            self.mode = VimMode::Normal;
        }
    }
}

fn char_is_operator(c: char, op: VimOperator) -> bool {
    match op {
        VimOperator::Delete => c == 'd',
        VimOperator::Change => c == 'c',
        VimOperator::Yank => c == 'y',
        VimOperator::Indent => c == '>',
        VimOperator::Outdent => c == '<',
        _ => false,
    }
}

fn parse_motion_key(key: VimKey) -> Option<VimMotion> {
    match key {
        VimKey::Char('h') | VimKey::Left => Some(VimMotion::Left),
        VimKey::Char('l') | VimKey::Right | VimKey::Space => Some(VimMotion::Right),
        VimKey::Char('j') | VimKey::Down => Some(VimMotion::Down),
        VimKey::Char('k') | VimKey::Up => Some(VimMotion::Up),
        VimKey::Char('w') => Some(VimMotion::WordForward),
        VimKey::Char('W') => Some(VimMotion::BigWordForward),
        VimKey::Char('b') => Some(VimMotion::WordBackward),
        VimKey::Char('B') => Some(VimMotion::BigWordBackward),
        VimKey::Char('e') => Some(VimMotion::WordEnd),
        VimKey::Char('E') => Some(VimMotion::BigWordEnd),
        VimKey::Char('0') | VimKey::Home => Some(VimMotion::LineStart),
        VimKey::Char('^') => Some(VimMotion::FirstNonBlank),
        VimKey::Char('$') | VimKey::End => Some(VimMotion::LineEnd),
        VimKey::Char('G') => Some(VimMotion::DocEnd),
        VimKey::Char('+') | VimKey::Enter => Some(VimMotion::NextLine),
        VimKey::Char('-') | VimKey::Char('_') => Some(VimMotion::PrevLine),
        VimKey::PageDown => Some(VimMotion::PageDown),
        VimKey::PageUp => Some(VimMotion::PageUp),
        _ => None,
    }
}

fn motion_is_linewise(motion: VimMotion) -> bool {
    matches!(
        motion,
        VimMotion::Down
            | VimMotion::Up
            | VimMotion::DocStart
            | VimMotion::DocEnd
            | VimMotion::NextLine
            | VimMotion::PrevLine
            | VimMotion::PageDown
            | VimMotion::PageUp
    )
}

fn parse_text_object(c: char) -> Option<VimTextObjectKind> {
    Some(match c {
        'w' => VimTextObjectKind::Word,
        'W' => VimTextObjectKind::BigWord,
        '"' => VimTextObjectKind::Quote('"'),
        '\'' => VimTextObjectKind::Quote('\''),
        '`' => VimTextObjectKind::Quote('`'),
        '(' | ')' | 'b' => VimTextObjectKind::Bracket('('),
        '{' | '}' | 'B' => VimTextObjectKind::Bracket('{'),
        '[' | ']' => VimTextObjectKind::Bracket('['),
        '<' | '>' => VimTextObjectKind::Bracket('<'),
        't' => VimTextObjectKind::Tag,
        'p' => VimTextObjectKind::Paragraph,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: VimKey) -> VimInput {
        VimInput::key(k)
    }

    fn ch(c: char) -> VimInput {
        VimInput::key(VimKey::Char(c))
    }

    fn feed_all(engine: &mut VimEngine, inputs: Vec<VimInput>) -> VimOutput {
        let mut out = VimOutput::default();
        for input in inputs {
            let mut step = engine.feed(input);
            out.commands.append(&mut step.commands);
            if let Some(replay) = step.replay {
                let mut replay_out = VimOutput::default();
                engine.feed_replay(&replay, &mut replay_out);
                out.commands.append(&mut replay_out.commands);
            }
        }
        out
    }

    #[test]
    fn counts_and_motions_parse() {
        let mut e = VimEngine::new();
        let out = feed_all(&mut e, vec![ch('3'), ch('j')]);
        assert_eq!(
            out.commands,
            vec![VimCommand::Move {
                motion: VimMotion::Down,
                count: 3,
                extend: false
            }]
        );
        let out = feed_all(&mut e, vec![ch('g'), ch('g')]);
        assert_eq!(
            out.commands,
            vec![VimCommand::Move {
                motion: VimMotion::DocStart,
                count: 1,
                extend: false
            }]
        );
    }

    #[test]
    fn operator_motion_and_doubled_line_operator() {
        let mut e = VimEngine::new();
        let out = feed_all(&mut e, vec![ch('d'), ch('w')]);
        assert_eq!(
            out.commands,
            vec![VimCommand::Operator {
                operator: VimOperator::Delete,
                target: VimTarget::Motion(VimMotion::WordForward),
                count: 1,
                register: None,
                linewise: false,
            }]
        );
        let out = feed_all(&mut e, vec![ch('2'), ch('y'), ch('y')]);
        assert_eq!(
            out.commands,
            vec![VimCommand::Operator {
                operator: VimOperator::Yank,
                target: VimTarget::Line,
                count: 2,
                register: None,
                linewise: true,
            }]
        );
    }

    #[test]
    fn insert_mode_text_and_escape_records_dot() {
        let mut e = VimEngine::new();
        let out = feed_all(
            &mut e,
            vec![
                ch('i'),
                ch('a'),
                ch('b'),
                key(VimKey::Space),
                key(VimKey::Esc),
            ],
        );
        assert_eq!(
            out.commands,
            vec![
                VimCommand::EnterInsert(InsertPosition::Before),
                VimCommand::InsertText("a".into()),
                VimCommand::InsertText("b".into()),
                VimCommand::InsertText(" ".into()),
                VimCommand::LeaveInsert,
            ]
        );
        assert_eq!(e.mode(), VimMode::Normal);
        let out = feed_all(&mut e, vec![ch('.')]);
        assert_eq!(
            out.commands.first(),
            Some(&VimCommand::EnterInsert(InsertPosition::Before))
        );
        assert!(out.commands.contains(&VimCommand::InsertText("a".into())));
    }

    #[test]
    fn visual_mode_and_text_object() {
        let mut e = VimEngine::new();
        let out = feed_all(&mut e, vec![ch('v'), ch('i'), ch('w')]);
        assert_eq!(
            out.commands,
            vec![
                VimCommand::EnterVisual { linewise: false },
                VimCommand::VisualTextObject {
                    around: false,
                    kind: VimTextObjectKind::Word,
                    count: 1,
                    linewise: false,
                },
            ]
        );
        assert_eq!(e.mode(), VimMode::Visual);
        let out = feed_all(&mut e, vec![ch('d')]);
        assert_eq!(
            out.commands,
            vec![VimCommand::Operator {
                operator: VimOperator::Delete,
                target: VimTarget::Selection,
                count: 1,
                register: None,
                linewise: false,
            }]
        );
        assert_eq!(e.mode(), VimMode::Normal);
    }

    #[test]
    fn search_command_line_and_ex() {
        let mut e = VimEngine::new();
        let out = feed_all(
            &mut e,
            vec![ch('/'), ch('f'), ch('o'), ch('o'), key(VimKey::Enter)],
        );
        assert_eq!(
            out.commands,
            vec![VimCommand::Search {
                query: "foo".into(),
                direction: SearchDirection::Forward,
                count: 1,
            }]
        );
        let out = feed_all(&mut e, vec![ch('n')]);
        assert!(matches!(
            out.commands.as_slice(),
            [VimCommand::SearchRepeat {
                reverse: false,
                count: 1
            }]
        ));
        let out = feed_all(&mut e, vec![ch(':'), ch('w'), ch('q'), key(VimKey::Enter)]);
        assert_eq!(out.commands, vec![VimCommand::Ex("wq".into())]);
    }

    #[test]
    fn registers_and_repeat_find() {
        let mut e = VimEngine::new();
        e.store_register(Some('a'), "hello".into(), false);
        assert_eq!(e.register(Some('a')).unwrap().text, "hello");
        let out = feed_all(&mut e, vec![ch('"'), ch('a'), ch('p')]);
        assert_eq!(
            out.commands,
            vec![VimCommand::Paste {
                before: false,
                count: 1,
                register: Some('a'),
                replace_selection: false,
            }]
        );
        let out = feed_all(&mut e, vec![ch('f'), ch('x'), ch(';'), ch(',')]);
        assert!(matches!(
            out.commands[0],
            VimCommand::Move {
                motion: VimMotion::FindChar { ch: 'x', .. },
                ..
            }
        ));
        assert!(matches!(
            out.commands[1],
            VimCommand::Move {
                motion: VimMotion::RepeatFind { reverse: false },
                ..
            }
        ));
    }

    #[test]
    fn command_line_backspace_cancels_when_empty() {
        let mut e = VimEngine::new();
        let _ = e.feed(ch(':'));
        assert_eq!(e.mode(), VimMode::CommandLine);
        let _ = e.feed(key(VimKey::Backspace));
        assert_eq!(e.mode(), VimMode::Normal);
    }
}
