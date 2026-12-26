//! The Regions of AWS: code, the name AWS's console gives it, and its partition. The codes are the S3 model's location
//! constraints and `us-east-1` (a test in `aws-s3` holds the table to the model); the names are AWS's, which no vendored model
//! carries. doze-cloud answers for any Region name (each is kept apart); this table is for what lists or checks Regions by name.

/// AWS's commercial partition.
pub const AWS: &str = "aws";
/// AWS in China.
pub const AWS_CN: &str = "aws-cn";
/// AWS GovCloud (US).
pub const AWS_US_GOV: &str = "aws-us-gov";

/// The Region kept in a service's own directory; every other Region is kept under its `regions/<code>` directory. A service's
/// actors, `aws_actor::key_of`, the console and `doze-cloud aws data` all read the layout by this one name.
pub const HOME: &str = "us-east-1";

/// One Region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub code: &'static str,
    pub name: &'static str,
    pub partition: &'static str,
}

const fn r(code: &'static str, name: &'static str, partition: &'static str) -> Region {
    Region {
        code,
        name,
        partition,
    }
}

/// Every Region, the commercial partition's first (in the order AWS's console lists them), then China's and GovCloud's.
pub const ALL: &[Region] = &[
    r("us-east-1", "US East (N. Virginia)", AWS),
    r("us-east-2", "US East (Ohio)", AWS),
    r("us-west-1", "US West (N. California)", AWS),
    r("us-west-2", "US West (Oregon)", AWS),
    r("af-south-1", "Africa (Cape Town)", AWS),
    r("ap-east-1", "Asia Pacific (Hong Kong)", AWS),
    r("ap-east-2", "Asia Pacific (Taipei)", AWS),
    r("ap-northeast-1", "Asia Pacific (Tokyo)", AWS),
    r("ap-northeast-2", "Asia Pacific (Seoul)", AWS),
    r("ap-northeast-3", "Asia Pacific (Osaka)", AWS),
    r("ap-south-1", "Asia Pacific (Mumbai)", AWS),
    r("ap-south-2", "Asia Pacific (Hyderabad)", AWS),
    r("ap-southeast-1", "Asia Pacific (Singapore)", AWS),
    r("ap-southeast-2", "Asia Pacific (Sydney)", AWS),
    r("ap-southeast-3", "Asia Pacific (Jakarta)", AWS),
    r("ap-southeast-4", "Asia Pacific (Melbourne)", AWS),
    r("ap-southeast-5", "Asia Pacific (Malaysia)", AWS),
    r("ap-southeast-6", "Asia Pacific (New Zealand)", AWS),
    r("ap-southeast-7", "Asia Pacific (Thailand)", AWS),
    r("ca-central-1", "Canada (Central)", AWS),
    r("ca-west-1", "Canada West (Calgary)", AWS),
    r("eu-central-1", "Europe (Frankfurt)", AWS),
    r("eu-central-2", "Europe (Zurich)", AWS),
    r("eu-north-1", "Europe (Stockholm)", AWS),
    r("eu-south-1", "Europe (Milan)", AWS),
    r("eu-south-2", "Europe (Spain)", AWS),
    r("eu-west-1", "Europe (Ireland)", AWS),
    r("eu-west-2", "Europe (London)", AWS),
    r("eu-west-3", "Europe (Paris)", AWS),
    r("il-central-1", "Israel (Tel Aviv)", AWS),
    r("me-central-1", "Middle East (UAE)", AWS),
    r("me-south-1", "Middle East (Bahrain)", AWS),
    r("mx-central-1", "Mexico (Central)", AWS),
    r("sa-east-1", "South America (Sao Paulo)", AWS),
    r("cn-north-1", "China (Beijing)", AWS_CN),
    r("cn-northwest-1", "China (Ningxia)", AWS_CN),
    r("us-gov-east-1", "AWS GovCloud (US-East)", AWS_US_GOV),
    r("us-gov-west-1", "AWS GovCloud (US-West)", AWS_US_GOV),
];

/// The Regions of `partition`, in [`ALL`]'s order.
pub fn of_partition(partition: &str) -> impl Iterator<Item = &'static Region> + use<'_> {
    ALL.iter().filter(move |r| r.partition == partition)
}

/// The Region of `code`, when AWS has one.
#[must_use]
pub fn find(code: &str) -> Option<&'static Region> {
    ALL.iter().find(|r| r.code == code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_code_is_listed_once_and_found() {
        for (i, a) in ALL.iter().enumerate() {
            assert!(
                ALL.iter().skip(i + 1).all(|b| b.code != a.code),
                "{} twice",
                a.code
            );
        }
        assert_eq!(
            find("mx-central-1").map(|r| r.name),
            Some("Mexico (Central)")
        );
        assert_eq!(find("EU"), None);
        assert_eq!(of_partition(AWS_CN).count(), 2);
        assert_eq!(of_partition(AWS).next().map(|r| r.code), Some("us-east-1"));
    }
}
