//! An enum whose every variant has one name on the wire (`ACTIVE`, `CREATE_COMPLETE`, ...): answered, stored and read back as
//! that name. Stored as the name, not as a variant number, so a record written when the field was a `String` opens unchanged,
//! and the order of the variants can change.
//!
//! The crate using [`wire_names!`](crate::wire_names) depends on `serde`; this one does not.

/// Declares an enum with `as_str` (its wire name), `parse` (the variant a name is) and `Display`, serialized as its name
/// and deserialized from it. A name no variant has is refused, naming the ones there are.
///
/// ```ignore
/// aws_core::wire_names! {
///     /// A light.
///     pub enum Light {
///         Red = "RED",
///         Green = "GREEN",
///     }
/// }
/// assert_eq!(Light::Red.as_str(), "RED");
/// assert_eq!(Light::parse("GREEN"), Some(Light::Green));
/// ```
#[macro_export]
macro_rules! wire_names {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $($(#[$vmeta:meta])* $variant:ident = $wire:literal,)+
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis enum $name {
            $($(#[$vmeta])* $variant,)+
        }

        impl $name {
            /// Every wire name, in declaration order.
            $vis const NAMES: &'static [&'static str] = &[$($wire),+];

            /// Its name on the wire.
            $vis const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }

            /// The variant named `name`, if one is.
            $vis fn parse(name: &str) -> ::core::option::Option<Self> {
                match name {
                    $($wire => ::core::option::Option::Some(Self::$variant),)+
                    _ => ::core::option::Option::None,
                }
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, s: S) -> ::core::result::Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> ::core::result::Result<Self, D::Error> {
                let name = <::std::string::String as ::serde::Deserialize>::deserialize(d)?;
                Self::parse(&name)
                    .ok_or_else(|| <D::Error as ::serde::de::Error>::unknown_variant(&name, Self::NAMES))
            }
        }
    };
}
