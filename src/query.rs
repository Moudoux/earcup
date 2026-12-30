//! Every question earcup can ask. A [`Query`] can only be made in this file, and making one
//! from anything but a GET command doesn't compile, so reading can't change a setting. The
//! messages that do are in `change.rs`.

/// The two command sets of the protocol; the value is the frame type that carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Table {
    One = 0x0c,
    Two = 0x0e,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query {
    table: Table,
    bytes: [u8; 3],
    len: usize,
}

/// The GET commands in use. Each reply has the command number plus one.
const fn is_get(table: Table, command: u8) -> bool {
    match table {
        Table::One => matches!(
            command,
            0x00 // protocol version
                | 0x04 // device info
                | 0x06 // supported functions
                | 0x12 // codec and other common status
                | 0x20 // power settings: the options
                | 0x22 // battery
                | 0x26 // power settings
                | 0x50 // equaliser capability
                | 0x56 // equaliser
                | 0x5a // equaliser band frequencies
                | 0x66 // noise control
                | 0xd0 // general setting: its name
                | 0xd6 // general setting: its value
                | 0xe6 // audio settings
                | 0xf6 // system settings
                | 0xfa // system settings, extended
        ),
        Table::Two => matches!(
            command,
            0x06 // supported functions
                | 0x46 // voice guidance
        ),
    }
}

impl Query {
    const fn new(table: Table, command: u8, subject: u8) -> Self {
        assert!(is_get(table, command), "a query is a GET command");
        Self {
            table,
            bytes: [command, subject, 0],
            len: 2,
        }
    }

    /// For the commands that also want a language. 1 is English.
    const fn in_english(table: Table, command: u8, subject: u8) -> Self {
        let mut query = Self::new(table, command, subject);
        query.bytes[2] = 1;
        query.len = 3;
        query
    }

    pub const fn table(&self) -> Table {
        self.table
    }

    pub fn payload(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// Whether `reply` answers this query: the command plus one, about the same subject.
    pub fn is_answered_by(&self, kind: u8, reply: &[u8]) -> bool {
        kind == self.table as u8 && reply.starts_with(&[self.bytes[0] + 1, self.bytes[1]])
    }
}

pub const PROTOCOL: Query = Query::new(Table::One, 0x00, 0x00);
pub const MODEL: Query = Query::new(Table::One, 0x04, 0x01);
pub const FIRMWARE: Query = Query::new(Table::One, 0x04, 0x02);
pub const FUNCTIONS_ONE: Query = Query::new(Table::One, 0x06, 0x00);
pub const FUNCTIONS_TWO: Query = Query::new(Table::Two, 0x06, 0x00);

/// Something to read once the headset said which functions it has.
#[derive(Clone, Copy)]
pub struct Item {
    /// Its name in backups.
    pub key: &'static str,
    pub query: Query,
    /// Read when the headset has one of these functions...
    needs: &'static [u8],
    /// ...and, if it has several variants of a query, none of these better ones.
    unless: &'static [u8],
    /// A setting that belongs in a backup, not passing state such as the battery level.
    pub setting: bool,
}

impl Item {
    const fn setting(key: &'static str, needs: &'static [u8], query: Query) -> Self {
        Self {
            key,
            query,
            needs,
            unless: &[],
            setting: true,
        }
    }

    const fn state(key: &'static str, needs: &'static [u8], query: Query) -> Self {
        let mut item = Self::setting(key, needs, query);
        item.setting = false;
        item
    }

    const fn unless(mut self, better: &'static [u8]) -> Self {
        self.unless = better;
        self
    }

    /// Whether a headset with these functions (of the query's table) answers it.
    pub fn applies(&self, functions: &[u8]) -> bool {
        let has_one = |ids: &[u8]| ids.iter().any(|id| functions.contains(id));
        has_one(self.needs) && !has_one(self.unless)
    }
}

/// The noise control message of the WH-1000XM5, which `change.rs` can also send back.
pub const NOISE_CONTROL: Item =
    Item::setting("noise_control", &[0x6b], Query::new(Table::One, 0x66, 0x17));

/// Which modes the headset's button goes through.
pub const NOISE_BUTTON: Item =
    Item::setting("noise_button", &[0x69], Query::new(Table::One, 0x66, 0x30));

/// DSEE, Sony's upscaling of compressed music.
pub const DSEE: Item = Item::setting("dsee", &[0xe2], Query::new(Table::One, 0xe6, 0x01));

/// Whether the sound quality or a stable connection comes first. `e3` and `e7` have messages of
/// their own.
pub const CONNECTION_PRIORITY: Item = Item::setting(
    "connection_priority",
    &[0xe1],
    Query::new(Table::One, 0xe6, 0x00),
)
.unless(&[0xe3, 0xe7]);

/// Speak-to-Chat, which pauses the music while you talk. Its options are a message of their own.
pub const SPEAK_TO_CHAT: Item =
    Item::setting("speak_to_chat", &[0xfc], Query::new(Table::One, 0xf6, 0x0c));
pub const SPEAK_TO_CHAT_CONFIG: Item = Item::setting(
    "speak_to_chat_config",
    &[0xfc],
    Query::new(Table::One, 0xfa, 0x0c),
);

/// Pausing the music when the headphones are taken off.
pub const PAUSE_WHEN_REMOVED: Item = Item::setting(
    "pause_when_removed",
    &[0xf1],
    Query::new(Table::One, 0xf6, 0x01),
);

/// When the headphones switch themselves off. The reply also has the time picked last.
pub const AUTO_POWER_OFF: Item = Item::setting(
    "auto_power_off",
    &[0x25],
    Query::new(Table::One, 0x26, 0x05),
);

/// Which of these the headset has. Only asked before a change, so it isn't in backups.
pub const AUTO_POWER_OFF_OPTIONS: Item = Item::state(
    "auto_power_off_options",
    &[0x25],
    Query::new(Table::One, 0x20, 0x05),
);

/// Which voice assistant the headphones start.
pub const VOICE_ASSISTANT: Item = Item::setting(
    "voice_assistant",
    &[0xf4],
    Query::new(Table::One, 0xf6, 0x04),
);

/// The spoken messages. The reply also has their language.
pub const VOICE_GUIDANCE: Item = Item::setting(
    "voice_guidance",
    &[0x41, 0x42],
    Query::new(Table::Two, 0x46, 0x01),
);

/// The "general settings": the question for the name of each, and for its value. Which number is
/// which setting differs between models, so go by the name.
pub const GENERAL: [(Item, Item); 4] = [
    (
        Item::setting(
            "general_1_name",
            &[0xd1],
            Query::in_english(Table::One, 0xd0, 0xd1),
        ),
        Item::setting("general_1", &[0xd1], Query::new(Table::One, 0xd6, 0xd1)),
    ),
    (
        Item::setting(
            "general_2_name",
            &[0xd2],
            Query::in_english(Table::One, 0xd0, 0xd2),
        ),
        Item::setting("general_2", &[0xd2], Query::new(Table::One, 0xd6, 0xd2)),
    ),
    (
        Item::setting(
            "general_3_name",
            &[0xd3],
            Query::in_english(Table::One, 0xd0, 0xd3),
        ),
        Item::setting("general_3", &[0xd3], Query::new(Table::One, 0xd6, 0xd3)),
    ),
    (
        Item::setting(
            "general_4_name",
            &[0xd4],
            Query::in_english(Table::One, 0xd0, 0xd4),
        ),
        Item::setting("general_4", &[0xd4], Query::new(Table::One, 0xd6, 0xd4)),
    ),
];

const ANY_PRESET_EQ: &[u8] = &[0x50, 0x52, 0x57];

/// The equaliser: the active preset and its levels. The other presets' can't be asked for.
pub const EQ: Item = Item::setting("eq", ANY_PRESET_EQ, Query::new(Table::One, 0x56, 0x00));

/// Which frequency each band is.
pub const EQ_BANDS: Item = Item::setting(
    "eq_bands",
    ANY_PRESET_EQ,
    Query::new(Table::One, 0x5a, 0x00),
);

/// How many bands and steps the equaliser has, and its presets: a query for each variant.
pub const EQ_CAPABILITY: [Item; 3] = [
    Item::setting(
        "eq_capability",
        &[0x50],
        Query::in_english(Table::One, 0x50, 0x00),
    ),
    Item::setting(
        "eq_capability",
        &[0x52],
        Query::in_english(Table::One, 0x50, 0x02),
    )
    .unless(&[0x50]),
    Item::setting(
        "eq_capability",
        &[0x57],
        Query::in_english(Table::One, 0x50, 0x04),
    )
    .unless(&[0x50, 0x52]),
];

/// Everything earcup reads, with the function numbers that offer it. The mapping follows
/// `HeadphonesV2.cpp` in <https://github.com/mos9527/SonyHeadphonesClient>.
pub const ITEMS: &[Item] = {
    use Table::{One, Two};
    &[
        Item::state("battery", &[0x20], Query::new(One, 0x22, 0x00)),
        Item::state("battery", &[0x28], Query::new(One, 0x22, 0x08)).unless(&[0x20]),
        Item::state("codec", &[0x12], Query::new(One, 0x12, 0x02)),
        NOISE_CONTROL,
        Item::setting("noise_control", &[0x6d], Query::new(One, 0x66, 0x19)).unless(&[0x6b]),
        NOISE_BUTTON,
        EQ_CAPABILITY[0],
        EQ_CAPABILITY[1],
        EQ_CAPABILITY[2],
        EQ_BANDS,
        EQ,
        DSEE,
        Item::setting("connection_priority", &[0xe3], Query::new(One, 0xe6, 0x02)).unless(&[0xe7]),
        CONNECTION_PRIORITY,
        SPEAK_TO_CHAT,
        SPEAK_TO_CHAT_CONFIG,
        PAUSE_WHEN_REMOVED,
        AUTO_POWER_OFF,
        Item::setting("auto_power_off", &[0x24], Query::new(One, 0x26, 0x04)).unless(&[0x25]),
        VOICE_ASSISTANT,
        Item::setting("quick_access", &[0xfd], Query::new(One, 0xf6, 0x0d)),
        GENERAL[0].0,
        GENERAL[0].1,
        GENERAL[1].0,
        GENERAL[1].1,
        GENERAL[2].0,
        GENERAL[2].1,
        GENERAL[3].0,
        GENERAL[3].1,
        VOICE_GUIDANCE,
        Item::setting(
            "voice_guidance_volume",
            &[0x42, 0x43],
            Query::new(Two, 0x46, 0x20),
        ),
    ]
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_sent_is_a_get() {
        let fixed = [PROTOCOL, MODEL, FIRMWARE, FUNCTIONS_ONE, FUNCTIONS_TWO];
        let items = ITEMS.iter().chain([&AUTO_POWER_OFF_OPTIONS]);
        for query in items.map(|i| i.query).chain(fixed) {
            assert!(is_get(query.table(), query.payload()[0]), "{query:?}");
        }
    }

    #[test]
    fn no_set_command_counts_as_a_get() {
        // Every SET command of both tables, 0xf8 (which also resets the headset) among them.
        let sets = [
            0x18, 0x24, 0x28, 0x34, 0x38, 0x3e, 0x48, 0x4c, 0x58, 0x64, 0x68, 0x74, 0x78, 0x84,
            0x88, 0x94, 0x98, 0xa4, 0xa8, 0xb8, 0xc4, 0xd8, 0xe8, 0xf4, 0xf8, 0xfc, 0x3c, 0x44,
            0x54, 0x7c,
        ];
        for command in sets {
            assert!(!is_get(Table::One, command), "{command:#x}");
            assert!(!is_get(Table::Two, command), "{command:#x}");
        }
    }

    #[test]
    fn each_key_is_read_at_most_once() {
        let every_function: Vec<u8> = (0..=255).collect();
        let mut keys: Vec<_> = ITEMS
            .iter()
            .filter(|i| i.applies(&every_function))
            .map(|i| i.key)
            .collect();
        let all = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), all);
    }

    #[test]
    fn replies_must_match_table_command_and_subject() {
        let query = Query::new(Table::One, 0x66, 0x17);
        assert!(query.is_answered_by(0x0c, &[0x67, 0x17, 1]));
        assert!(!query.is_answered_by(0x0e, &[0x67, 0x17, 1]));
        assert!(!query.is_answered_by(0x0c, &[0x69, 0x17, 1]));
        assert!(!query.is_answered_by(0x0c, &[0x67, 0x30, 1]));
        assert!(!query.is_answered_by(0x0c, &[]));
    }
}
