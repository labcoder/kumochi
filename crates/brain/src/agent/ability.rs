use kumochi_protocol::local_tier;
use kumochi_protocol::message::ConnectionKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Short {
    Nothing,
    Words,
    Number(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    Looks,
    Small,
    Lasts,
    Send,
    Pay,
    DeletePermanently,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Audience {
    Drawing,
    Draft,
    Direct,
    MainOnly,
    Hidden,
    Exact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ability {
    pub(crate) name: &'static str,
    pub(crate) says: &'static str,
    pub(crate) fields: &'static [&'static str],
    pub(crate) short: Short,
    pub(crate) effect: Effect,
    pub(crate) needs_folder: bool,
    pub(crate) needs_reader: bool,
    pub(crate) proof: &'static str,
    pub(crate) undo: Option<&'static str>,
    audience: Audience,
}

pub(crate) const TIMER: Offer = Offer {
    tool: &Ability {
        name: "timer",
        says: "Set or replace the countdown in seconds.",
        fields: &["seconds"],
        short: Short::Number("seconds"),
        effect: Effect::Small,
        needs_folder: false,
        needs_reader: false,
        proof: "saved deadline for this timer",
        undo: Some("cancel"),
        audience: Audience::Exact,
    },
    contract: Contract::Standard,
};

pub(crate) const ABILITIES: &[Ability] = &[
    Ability {
        name: "draw",
        says: "Describe what to draw or mark.",
        fields: &["records"],
        short: Short::Words,
        effect: Effect::Looks,
        needs_folder: false,
        needs_reader: false,
        proof: "painted scene revision",
        undo: Some("Esc"),
        audience: Audience::Drawing,
    },
    Ability {
        name: "draft_issue",
        says: "Draft a GitHub issue locally for review. Never file it.",
        fields: &["title", "body", "repo"],
        short: Short::Words,
        effect: Effect::Small,
        needs_folder: false,
        needs_reader: false,
        proof: "committed local draft card, not a filed issue",
        undo: Some("discard the draft"),
        audience: Audience::Draft,
    },
    Ability {
        name: "create_task",
        says: "Create an empty task with this title.",
        fields: &["title", "focus"],
        short: Short::Words,
        effect: Effect::Small,
        needs_folder: false,
        needs_reader: false,
        proof: "committed task id",
        undo: Some("delete the empty task"),
        audience: Audience::Hidden,
    },
    Ability {
        name: "focus",
        says: "Move typed input to this task.",
        fields: &["task"],
        short: Short::Number("task"),
        effect: Effect::Small,
        needs_folder: false,
        needs_reader: false,
        proof: "shell focus on the target task",
        undo: Some("restore previous focus"),
        audience: Audience::Hidden,
    },
    Ability {
        name: "search_history",
        says: "Find conversation excerpts matching these words.",
        fields: &["query", "task"],
        short: Short::Words,
        effect: Effect::Looks,
        needs_folder: false,
        needs_reader: true,
        proof: "committed search references",
        undo: None,
        audience: Audience::Direct,
    },
    Ability {
        name: "read_history",
        says: "Read a range of events in a task.",
        fields: &["task", "from", "to"],
        short: Short::Words,
        effect: Effect::Looks,
        needs_folder: false,
        needs_reader: true,
        proof: "committed event range",
        undo: None,
        audience: Audience::Direct,
    },
    Ability {
        name: "list_tasks",
        says: "List live tasks.",
        fields: &[],
        short: Short::Nothing,
        effect: Effect::Looks,
        needs_folder: false,
        needs_reader: true,
        proof: "committed task references",
        undo: None,
        audience: Audience::MainOnly,
    },
    Ability {
        name: "sum",
        says: "Calculate an exact arithmetic expression, including percentages and money.",
        fields: &["expression"],
        short: Short::Words,
        effect: Effect::Looks,
        needs_folder: false,
        needs_reader: false,
        proof: "exact value and unit",
        undo: None,
        audience: Audience::Exact,
    },
    *TIMER.tool,
];

/// The brain provides the schemas from the parsers; only these contracts differ by route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Contract {
    Standard,
    ShortDraw,
    LocalDraw,
    McpDraft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(crate) tool: &'static Ability,
    pub(crate) contract: Contract,
}

impl Offer {
    pub(crate) fn fields(self) -> &'static [&'static str] {
        match self.contract {
            Contract::LocalDraw => &["alt", "links", "shapes"],
            Contract::McpDraft => &["title", "body"],
            Contract::Standard | Contract::ShortDraw => self.tool.fields,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Menu<'a> {
    None,
    Exact,
    Chat {
        connection: ConnectionKind,
        model: &'a str,
        main: bool,
    },
}

impl Menu<'_> {
    pub(crate) fn offers(self) -> impl Iterator<Item = Offer> {
        ABILITIES.iter().filter_map(move |tool| {
            Some(Offer {
                tool,
                contract: self.contract(tool.audience)?,
            })
        })
    }

    fn contract(self, audience: Audience) -> Option<Contract> {
        use ConnectionKind::{AnthropicKey, ChatGpt, ClaudeCode, LocalChat};
        let Self::Chat {
            connection,
            model,
            main,
        } = self
        else {
            return (matches!(self, Self::Exact) && audience == Audience::Exact)
                .then_some(Contract::Standard);
        };
        match (connection, audience) {
            (LocalChat, Audience::Drawing) if local_tier::draws(model) => Some(Contract::LocalDraw),
            (ClaudeCode, Audience::Draft) => Some(Contract::McpDraft),
            (AnthropicKey, Audience::Drawing) if model == "claude-sonnet-5-6" => {
                Some(Contract::ShortDraw)
            }
            (ChatGpt | AnthropicKey | ClaudeCode, Audience::Drawing)
            | (ChatGpt | AnthropicKey, Audience::Draft | Audience::Direct) => {
                Some(Contract::Standard)
            }
            (ChatGpt | AnthropicKey, Audience::MainOnly) if main => Some(Contract::Standard),
            _ => None,
        }
    }
}
