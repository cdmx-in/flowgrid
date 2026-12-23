//! The closed sets of the two logs. Each one is a column with a CHECK in the migration, and
//! each one is written once here: the string is the stored and the JSON form.

/// An enum whose variants have one fixed text each.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[allow(dead_code)] // a closed set: some members are for code that is not here yet
        pub enum $name { $($variant),+ }
        #[allow(dead_code)]
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];
            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }
            pub fn parse(text: &str) -> Option<Self> {
                match text { $($text => Some($name::$variant),)+ _ => None }
            }
        }
        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }
    };
}

text_enum! {
    /// Which of the two logs a definition belongs to.
    Stream { Audit = "audit", Event = "event" }
}

text_enum! {
    Category {
        Auth = "auth", Users = "users", Projects = "projects", Runners = "runners",
        Runs = "runs", Integrations = "integrations", Settings = "settings",
        Security = "security", System = "system",
    }
}

text_enum! {
    /// The colour family of a row. The UI maps each to one of its status colours.
    Tone {
        Success = "success", Info = "info", Warning = "warning", Danger = "danger",
        Neutral = "neutral",
    }
}

text_enum! {
    /// A fixed list: `web/src/icons.tsx` draws each, and a test checks that it does.
    Icon {
        User = "user", UserPlus = "user_plus", UserOff = "user_off", Users = "users",
        Shield = "shield", ShieldAlert = "shield_alert", ShieldCheck = "shield_check",
        Key = "key", Lock = "lock", LogIn = "log_in", LogOut = "log_out",
        Folder = "folder", FolderPlus = "folder_plus", FileCode = "file_code",
        Settings = "settings", Server = "server", Pause = "pause", Play = "play",
        Ban = "ban", Rocket = "rocket", CheckCircle = "check_circle", XCircle = "x_circle",
        Clock = "clock", AlertTriangle = "alert_triangle", Info = "info", Plug = "plug",
        Github = "github", Download = "download", Eye = "eye", Refresh = "refresh",
        Activity = "activity", Hash = "hash", History = "history", Wifi = "wifi",
        WifiOff = "wifi_off", Trash = "trash", Circle = "circle", Scissors = "scissors",
        Skip = "skip",
    }
}

text_enum! {
    ActorKind {
        User = "user", Runner = "runner", System = "system", Anonymous = "anonymous",
    }
}

text_enum! {
    /// How the actor got in. `ApiToken` is reserved for the user-level API tokens.
    Via {
        None = "none", Session = "session", Sso = "sso", ApiToken = "api_token",
        Runner = "runner", System = "system",
    }
}

text_enum! {
    Outcome { Success = "success", Denied = "denied", Failed = "failed" }
}

text_enum! {
    /// A coarse, non-sensitive reason for a failure. Never an upstream message.
    ErrorKind {
        None = "", WrongPassword = "wrong_password", UnknownUser = "unknown_user",
        LockedOut = "locked_out", Forbidden = "forbidden", NotFound = "not_found",
        InvalidInput = "invalid_input", Conflict = "conflict", UpstreamError = "upstream_error",
        Internal = "internal",
    }
}

text_enum! {
    TargetKind {
        User = "user", Project = "project", Runner = "runner", Run = "run",
        Session = "session", Setting = "setting", Integration = "integration",
        SsoProvider = "sso_provider", NotificationChannel = "notification_channel",
        Webhook = "webhook", LogShipper = "log_shipper", ApiToken = "api_token",
        GithubApp = "github_app", AuditLog = "audit_log", System = "system",
    }
}

text_enum! {
    /// How a changed value is stored and shown.
    ValueType {
        Text = "text", Bool = "bool", Number = "number", Role = "role", Duration = "duration",
        Bytes = "bytes", List = "list", LongText = "long_text", Diff = "diff", Secret = "secret",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_variant_round_trips_through_its_text() {
        for c in Category::ALL {
            assert_eq!(Category::parse(c.as_str()), Some(*c));
        }
        for i in Icon::ALL {
            assert_eq!(Icon::parse(i.as_str()), Some(*i));
        }
        for t in TargetKind::ALL {
            assert_eq!(TargetKind::parse(t.as_str()), Some(*t));
        }
        assert_eq!(ErrorKind::parse(""), Some(ErrorKind::None));
        assert_eq!(Outcome::parse("nope"), None);
    }
}
