//! String-valued enums whose `serde` representation is exactly a TypeScript string union.
//!
//! The TypeScript core uses string unions (`"app_store" | "mac_app_store" | ...`) on the wire and in
//! storage. The macro below derives one Rust enum, `ALL`, `as_str`, `Display`, `FromStr` and
//! JSON-compatible `Serialize`/`Deserialize` from a single list, so the wire values cannot drift from
//! the variant names.

/// Error returned when a string does not match any variant of a [`wire_str_enum!`] enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownValue(pub String);

impl std::fmt::Display for UnknownValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown value: {}", self.0)
    }
}

impl std::error::Error for UnknownValue {}

/// Declares a string-valued enum with exact wire strings.
///
/// ```ignore
/// wire_str_enum! {
///     pub enum Store { AppStore => "app_store", PlayStore => "play_store" }
/// }
/// ```
macro_rules! wire_str_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident => $text:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        $vis enum $name {
            $(
                $(#[$variant_meta])*
                $variant,
            )+
        }

        impl $name {
            /// Every variant, in declaration order (the same order as the TypeScript array).
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The exact wire string.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)+
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = $crate::wire_str::UnknownValue;

            fn from_str(s: &str) -> ::std::result::Result<Self, Self::Err> {
                match s {
                    $($text => ::std::result::Result::Ok(Self::$variant),)+
                    _ => ::std::result::Result::Err($crate::wire_str::UnknownValue(s.to_owned())),
                }
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> ::std::result::Result<S::Ok, S::Error>
            where
                S: ::serde::Serializer,
            {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> ::std::result::Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                let s = <::std::string::String as ::serde::Deserialize>::deserialize(deserializer)?;
                <Self as ::std::str::FromStr>::from_str(&s).map_err(|_| {
                    <D::Error as ::serde::de::Error>::custom(format_args!(
                        "unknown {}: {}",
                        stringify!($name),
                        s
                    ))
                })
            }
        }
    };
}

pub(crate) use wire_str_enum;

#[cfg(test)]
mod tests {
    use super::*;

    wire_str_enum! {
        /// Test-only enum.
        enum Colour {
            Red => "red",
            DarkBlue => "dark_blue",
        }
    }

    #[test]
    fn round_trips_exact_strings() {
        assert_eq!(Colour::ALL, &[Colour::Red, Colour::DarkBlue]);
        assert_eq!(Colour::DarkBlue.as_str(), "dark_blue");
        assert_eq!("red".parse::<Colour>().unwrap(), Colour::Red);
        assert_eq!(
            serde_json::to_string(&Colour::DarkBlue).unwrap(),
            "\"dark_blue\""
        );
        assert_eq!(
            serde_json::from_str::<Colour>("\"red\"").unwrap(),
            Colour::Red
        );
    }

    #[test]
    fn rejects_unknown_strings() {
        let err = "magenta".parse::<Colour>().unwrap_err();
        assert_eq!(err, UnknownValue("magenta".to_owned()));
        assert!(serde_json::from_str::<Colour>("\"magenta\"").is_err());
    }
}
