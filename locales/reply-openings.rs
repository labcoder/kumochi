use kumochi_protocol::message::ReplyMood::{self, Excited, Happy, Sad};

pub(super) const SENTENCES: &[(&str, ReplyMood)] = &[
    ("¡enhorabuena!", Excited),
    ("siento mucho oír eso.", Sad),
    ("me alegra saberlo.", Happy),
    ("félicitations!", Excited),
    ("félicitations !", Excited),
    ("félicitations\u{a0}!", Excited),
    ("félicitations\u{202f}!", Excited),
    ("je suis désolé de l'apprendre.", Sad),
    ("ça me fait plaisir de l'apprendre.", Happy),
    ("parabéns!", Excited),
    ("lamento saber disso.", Sad),
    ("fico feliz em saber disso.", Happy),
];
