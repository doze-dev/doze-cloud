//! The names a call's resource goes by. A rule names a resource as its page and the rule's form do (`orders`, a bucket, a secret), and
//! a call names it as its operation takes it: a URL, an ARN with a kind, a version or a random suffix, a bucket with a key.
//! [`named`] tries a rule's pattern on each reading of what the call wrote, and nothing is looked up.

use crate::glob;

/// Whether `pattern` ([`glob`]) fits what a call to the service signed as `service` names: the text as written, its last name, or the
/// name its service knows it by.
#[must_use]
pub fn named(service: &str, resource: &str, pattern: &str) -> bool {
    let fits = |name: &str| glob::fits(pattern, name);
    // An address begins the same whatever it names: only a pattern of an address (or one that begins with a star) is about it, or `a*`
    // would fit every ARN.
    let address = resource.starts_with("arn:") || resource.starts_with("http");
    let whole = !address || pattern.starts_with(['*', '?']) || {
        let scheme = if resource.starts_with("arn:") {
            "arn:"
        } else {
            "http"
        };
        pattern.starts_with(scheme)
    };
    (whole && fits(resource))
        || fits(glob::last_name(resource))
        || own(service, resource).into_iter().flatten().any(fits)
        // A schedule given with no group is in the default one, by which its page is named.
        || (service == "scheduler" && !resource.contains('/') && fits(&format!("default/{resource}")))
}

/// The names `service` knows `resource` by, where neither the whole text nor its last name is one.
fn own<'a>(service: &str, resource: &'a str) -> [Option<&'a str>; 2] {
    let of_arn = resource
        .starts_with("arn:")
        .then(|| resource.splitn(6, ':').nth(5))
        .flatten();
    let written = of_arn.unwrap_or(resource);
    let one = |name: Option<&'a str>| [name.filter(|n| !n.is_empty()), None];
    match service {
        // An object's bucket.
        "s3" => one(written.split('/').next()),
        // `resize:prod`, `…:function:resize:prod`, `000000000000:function:resize`, `…:layer:common:3`.
        "lambda" => {
            let name = written
                .rsplit_once("function:")
                .or_else(|| written.split_once("layer:"))
                .map_or(written, |(_, name)| name);
            one(name.split(':').next())
        }
        // `…:log-group:/aws/lambda/resize:*`.
        "logs" => one(of_arn.and_then(|r| r.split(':').nth(1))),
        // `…:secret:market/db-a1B2c3`: Secrets Manager adds a hyphen and six characters to the name; an ARN may be given without.
        "secretsmanager" => {
            let name = of_arn.and_then(|r| r.strip_prefix("secret:"));
            [name, name.and_then(without_suffix)]
        }
        // A subscription's topic.
        "sns" => one(of_arn.and_then(|r| r.split(':').next())),
        // An execution's state machine, a version's or an alias's.
        "states" => one(of_arn.and_then(|r| r.split(':').nth(1))),
        // `table/orders/index/by-day`, `stream/clicks/consumer/c:1`, `stack/market/<id>`.
        "dynamodb" | "kinesis" | "cloudformation" => one(of_arn.and_then(|r| r.split('/').nth(1))),
        "kms" => one(of_arn.filter(|r| r.starts_with("alias/"))),
        // `parameter/market/db` is `/market/db`, and `parameter/flag` is `flag`; a name may carry a version or a label.
        "ssm" => {
            let name = of_arn
                .and_then(|r| r.strip_prefix("parameter"))
                .unwrap_or(written);
            let name = name.split(':').next();
            [name, name.and_then(|n| n.strip_prefix('/'))]
        }
        // `service/market/web` is `market/web`, `task-definition/market-web:5` is `market-web:5`, and its family `market-web`.
        "ecs" => {
            let name = of_arn
                .and_then(|r| r.split_once('/'))
                .map_or(written, |(_, name)| name);
            [Some(name), name.split(':').next()]
        }
        // A sender (`Market <orders@market.example>`) is its address's identity, or its domain's.
        "ses" => {
            let address = written
                .split_once('<')
                .and_then(|(_, a)| a.split('>').next())
                .unwrap_or(written);
            [Some(address), address.split_once('@').map(|(_, d)| d)]
        }
        _ => [None, None],
    }
}

/// `name` without the hyphen and six letters or digits Secrets Manager ends an ARN with.
fn without_suffix(name: &str) -> Option<&str> {
    let (name, suffix) = name.rsplit_once('-')?;
    (suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::named;

    /// The service, what a call wrote (`arn:…:` stands for the ARN up to its account), and the name it goes by.
    const NAMED: &str = "
        s3 | market-photos/products/a.jpg | market-photos
        s3 | market-photos | market-photos
        sqs | http://localhost:4566/000000000000/orders | orders
        lambda | arn:…:function:resize:prod | resize
        lambda | 000000000000:function:resize | resize
        lambda | resize:prod | resize
        lambda | arn:…:layer:common:3 | common
        logs | arn:…:log-group:/aws/lambda/a:* | /aws/lambda/a
        secretsmanager | arn:…:secret:market/db-a1B2c3 | market/db
        secretsmanager | arn:…:secret:market/db | market/db
        sns | arn:…:orders:c2f15d3b-85fc | orders
        sns | arn:…:orders | orders
        states | arn:…:execution:refund:run-1 | refund
        states | arn:…:stateMachine:refund:live | refund
        dynamodb | arn:…:table/orders/index/by-day | orders
        kinesis | arn:…:stream/clicks/consumer/c:1 | clicks
        cloudformation | arn:…:stack/market/0f0f | market
        kms | arn:…:alias/market | alias/market
        kms | alias/market | alias/market
        ssm | arn:…:parameter/market/db | /market/db
        ssm | arn:…:parameter/flag | flag
        ssm | /market/db:3 | /market/db
        ecs | arn:…:service/market/web | market/web
        ecs | arn:…:task-definition/web:5 | web:5
        ecs | web:5 | web
        scheduler | bread-order | default/bread-order
        ses | Market <orders@market.example> | orders@market.example
        ses | orders@market.example | market.example
    ";

    #[test]
    fn a_resource_is_named_as_its_page_names_it_however_the_call_wrote_it() {
        for row in NAMED.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let [service, wrote, name] = row.split(" | ").collect::<Vec<_>>()[..] else {
                panic!("{row}")
            };
            let account = format!("arn:aws:{service}:us-east-1:000000000000:");
            let resource = wrote.replace("arn:…:", &account);
            assert!(
                named(service, &resource, name),
                "{service} {resource} is {name}"
            );
            let near = format!("{name}-2");
            assert!(
                !named(service, &resource, &near),
                "{service} {resource} is not {near}"
            );
        }
    }

    #[test]
    fn a_short_pattern_does_not_fit_every_address() {
        let topic = "arn:aws:sns:us-east-1:000000000000:orders";
        let queue = "http://localhost:4566/000000000000/orders";
        assert!(!named("sns", topic, "a*"));
        assert!(!named("sqs", queue, "h*"));
        assert!(named("sns", topic, "arn:aws:sns:*:orders"));
        assert!(named("sqs", queue, "http://*/orders"));
        assert!(named("sqs", queue, "*"));
        // The kind in an ARN is not part of a name either.
        assert!(!named(
            "kinesis",
            "arn:aws:kinesis:us-east-1:000000000000:stream/clicks",
            "stream*"
        ));
    }
}
