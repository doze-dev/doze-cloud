//! ECR: repositories, and a repository's images on its page. The page leads with the commands that push to it, for the address
//! that works where doze-cloud runs (`repositoryUri`).

use super::Format::{Bytes, Flag, Json, Mono, Named, Pairs, Text as Plain, Time};
use super::{
    Create, Delete, Descriptor, Input, InputKind, Kind, List, Shape, Step, Sub, Tags, Text, Write,
    col, field, input, op,
};

/// What a tag call names: this repository, by its ARN.
const REPO: &str = r#"{"resourceArn":"arn:aws:ecr:{region}:{account}:repository/{id}"}"#;
/// What a call on the repository names.
const NAMED: &str = r#"{"repositoryName":"{id}"}"#;

/// How a tag mutability is said.
const MUTABILITY: &[(&str, &str)] = &[
    ("MUTABLE", "Mutable"),
    ("IMMUTABLE", "Immutable"),
    ("MUTABLE_WITH_EXCLUSION", "Mutable, with exclusions"),
    ("IMMUTABLE_WITH_EXCLUSION", "Immutable, with exclusions"),
];

pub(super) static ECR: Descriptor = Descriptor {
    service: "ecr",
    target: "ecr",
    kinds: &[Kind {
        id: "repositories",
        title: "Repositories",
        one: "repository",
        about: "Container images, pushed and pulled with docker, crane or any OCI client, behind ECR's login.",
        members: &["repositoryName"],
        list: List {
            step: Step::new(
                "DescribeRepositories",
                r#"{"maxResults":100,"nextToken":"{token}"}"#,
            ),
            items: "repositories",
            item_as: "repositoryName",
            token_out: "nextToken",
            id: "repositoryName",
            name: Text::at("repositoryName"),
            label: None,
            split: None,
        },
        columns: &[
            col("URI", "repositoryUri", Mono),
            col("Tag mutability", "imageTagMutability", Named(MUTABILITY)),
            col(
                "Scan on push",
                "imageScanningConfiguration.scanOnPush",
                Flag("On", "Off"),
            ),
            col("Created", "createdAt", Time),
        ],
        detail: &[
            Step::new("DescribeRepositories", r#"{"repositoryNames":["{id}"]}"#),
            // A repository with no policy answers a refusal: the field is then empty.
            Step::new("GetLifecyclePolicy", NAMED).optional(),
            Step::new("GetRepositoryPolicy", NAMED).optional(),
        ],
        fields: &[
            field("ARN", "repositories.0.repositoryArn", Mono),
            field("URI", "repositories.0.repositoryUri", Mono),
            field(
                "Tag mutability",
                "repositories.0.imageTagMutability",
                Named(MUTABILITY),
            ),
            field(
                "Scan on push",
                "repositories.0.imageScanningConfiguration.scanOnPush",
                Flag("On (stored, not scanned)", "Off"),
            ),
            field(
                "Encryption",
                "repositories.0.encryptionConfiguration.encryptionType",
                Plain,
            ),
            field("Created", "repositories.0.createdAt", Time),
            field("Lifecycle policy", "lifecyclePolicyText", Json),
            field("Repository policy", "policyText", Json),
        ],
        subs: &[Sub {
            title: "Images",
            step: Step::new(
                "DescribeImages",
                r#"{"repositoryName":"{id}","maxResults":100}"#,
            ),
            items: "imageDetails",
            item_as: "imageDigest",
            columns: &[
                col("Tags", "imageTags", Pairs),
                col("Digest", "imageDigest", Mono),
                col("Size", "imageSizeInBytes", Bytes),
                col("Pushed", "imagePushedAt", Time),
                col("Last pulled", "lastRecordedPullTime", Time),
                col("Media type", "imageManifestMediaType", Mono),
            ],
            link: None,
            more: "nextToken",
            add: None,
        }],
        create: Some(Create {
            inputs: &[
                Input {
                    required: true,
                    placeholder: "team/app",
                    ..input(
                        "repositoryName",
                        "Name",
                        "Lower-case letters, digits and ._-, with slashes to make a namespace.",
                        InputKind::Text,
                    )
                },
                Input {
                    required: true,
                    value: "MUTABLE",
                    ..input(
                        "imageTagMutability",
                        "Tag mutability",
                        "An immutable tag is never moved to another image once pushed.",
                        InputKind::Select(&["MUTABLE", "IMMUTABLE"]),
                    )
                },
            ],
            steps: &[Step::new(
                "CreateRepository",
                r#"{"repositoryName":"{form:repositoryName}","imageTagMutability":"{form:imageTagMutability}"}"#,
            )],
            name: Text::at(""),
            key: "repositoryName",
        }),
        delete: Some(Delete {
            verb: "Delete",
            step: Step::new(
                "DeleteRepository",
                r#"{"repositoryName":"{id}","force":true}"#,
            ),
            words: "Deleting removes the repository and every image in it; layers no other image uses are freed later.",
        }),
        tags: Some(Tags::new(
            Step::new("ListTagsForResource", REPO),
            "tags",
            Shape::KEY_VALUE,
            Write::Delta {
                add: op("TagResource", REPO),
                at: "tags",
                remove: op("UntagResource", REPO),
                keys: "tagKeys",
            },
        )),
        ..Kind::BARE
    }],
};
