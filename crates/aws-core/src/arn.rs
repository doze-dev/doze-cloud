//! Amazon Resource Names: `arn:<partition>:<service>:<region>:<account>:<resource>`. The resource is everything after the fifth
//! colon and may hold colons and slashes of its own (`function:f:prod`, `execution:machine:run`, `role/path/name`); the region or
//! the account is empty for a resource that has none (`arn:aws:s3:::bucket`, `arn:aws:iam::123456789012:role/r`).

/// An ARN, read: its five fields borrow the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arn<'a> {
    pub partition: &'a str,
    pub service: &'a str,
    pub region: &'a str,
    pub account: &'a str,
    pub resource: &'a str,
}

impl<'a> Arn<'a> {
    /// Reads `text` as an ARN; `None` when it does not start `arn:` or has fewer than six fields.
    // fuzz:parser fuzz_arn
    #[must_use]
    pub fn parse(text: &'a str) -> Option<Self> {
        let mut it = text.strip_prefix("arn:")?.splitn(5, ':');
        Some(Self {
            partition: it.next()?,
            service: it.next()?,
            region: it.next()?,
            account: it.next()?,
            resource: it.next()?,
        })
    }

    /// The resource's parts between colons: `function`, `f`, `prod` of `function:f:prod`.
    pub fn resource_parts(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.resource.split(':')
    }

    /// The resource's `n`th part between colons (from 0), when it has one.
    #[must_use]
    pub fn resource_part(&self, n: usize) -> Option<&'a str> {
        self.resource_parts().nth(n)
    }

    /// The resource's last part after a colon or a slash: a queue's, topic's or role's name, an execution's id.
    #[must_use]
    pub fn name(&self) -> &'a str {
        self.resource
            .rsplit([':', '/'])
            .next()
            .unwrap_or(self.resource)
    }
}

/// The last part after a colon of `text`, an ARN or a bare name (a queue's name, given its ARN or the name alone).
#[must_use]
pub fn last_part(text: &str) -> &str {
    text.rsplit(':').next().unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fields_are_read_and_the_resource_keeps_its_colons() {
        let a = Arn::parse("arn:aws:lambda:eu-west-1:123456789012:function:f:prod");
        assert_eq!(
            a,
            Some(Arn {
                partition: "aws",
                service: "lambda",
                region: "eu-west-1",
                account: "123456789012",
                resource: "function:f:prod",
            })
        );
        let a = a.unwrap_or_else(|| unreachable!());
        assert_eq!(a.resource_part(1), Some("f"));
        assert_eq!(a.resource_part(2), Some("prod"));
        assert_eq!(a.resource_part(3), None);
        assert_eq!(a.name(), "prod");
    }

    #[test]
    fn empty_fields_and_slashes_are_kept_as_given() {
        let s3 = Arn::parse("arn:aws:s3:::bucket/key").unwrap_or_else(|| unreachable!());
        assert_eq!((s3.region, s3.account, s3.resource), ("", "", "bucket/key"));
        let role = Arn::parse("arn:aws:iam::1:role/path/r").unwrap_or_else(|| unreachable!());
        assert_eq!((role.region, role.name()), ("", "r"));
        assert_eq!(
            Arn::parse("arn:aws-cn:sqs:cn-north-1:1:q").map(|a| a.partition),
            Some("aws-cn")
        );
    }

    #[test]
    fn what_is_not_an_arn_is_refused() {
        for text in ["", "arn", "arn:aws:sqs:r:a", "urn:aws:sqs:r:a:q", "queue"] {
            assert_eq!(Arn::parse(text), None, "{text}");
        }
        assert_eq!(last_part("arn:aws:sqs:r:a:q"), "q");
        assert_eq!(last_part("q"), "q");
    }
}
