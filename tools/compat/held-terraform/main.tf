# Resources whose operations doze-cloud holds (accepts and stores, not active), applied and refreshed against a local doze-cloud by
# tools/compat/held-terraform.ts: the refresh after the apply must plan no change. Resources of built operations appear only as
# what the held ones point at (a log group, a bucket, an HTTP API).

terraform {
  required_providers {
    aws = { source = "hashicorp/aws", version = "~> 6.0" }
  }
}

variable "endpoint" {
  type = string
}

provider "aws" {
  region                      = "us-east-1"
  access_key                  = "test"
  secret_key                  = "test"
  skip_credentials_validation = true
  skip_metadata_api_check     = true
  skip_requesting_account_id  = true
  s3_use_path_style           = true
  endpoints {
    apigateway = var.endpoint
    apigatewayv2 = var.endpoint
    cloudwatch = var.endpoint
    iam        = var.endpoint
    lambda     = var.endpoint
    logs       = var.endpoint
    s3         = var.endpoint
    ssm        = var.endpoint
    sts        = var.endpoint
  }
}

resource "aws_cloudwatch_log_group" "held" {
  name = "held-terraform"
}

resource "aws_cloudwatch_log_delivery_source" "held" {
  name         = "held-source"
  log_type     = "APPLICATION_LOGS"
  resource_arn = "arn:aws:bedrock:us-east-1:000000000000:knowledge-base/HELD123456"
}

resource "aws_cloudwatch_log_delivery_destination" "held" {
  name = "held-destination"
  delivery_destination_configuration {
    destination_resource_arn = aws_cloudwatch_log_group.held.arn
  }
}

resource "aws_cloudwatch_log_delivery" "held" {
  delivery_source_name     = aws_cloudwatch_log_delivery_source.held.name
  delivery_destination_arn = aws_cloudwatch_log_delivery_destination.held.arn
}

resource "aws_cloudwatch_log_anomaly_detector" "held" {
  detector_name           = "held-detector"
  log_group_arn_list      = [aws_cloudwatch_log_group.held.arn]
  anomaly_visibility_time = 7
  evaluation_frequency    = "TEN_MIN"
  enabled                 = true
}

resource "aws_ssm_maintenance_window" "held" {
  name     = "held-window"
  schedule = "cron(0 16 ? * TUE *)"
  duration = 3
  cutoff   = 1
}

resource "aws_ssm_patch_baseline" "held" {
  name             = "held-baseline"
  approved_patches = ["KB123456"]
}

resource "aws_ssm_association" "held" {
  name = "AWS-RunShellScript"
  targets {
    key    = "tag:Role"
    values = ["held"]
  }
  parameters = {
    commands = "echo held"
  }
}

resource "aws_lambda_capacity_provider" "held" {
  name = "held-capacity"
  vpc_config {
    subnet_ids         = ["subnet-0123456789abcdef0"]
    security_group_ids = ["sg-0123456789abcdef0"]
  }
  permissions_config {
    capacity_provider_operator_role_arn = "arn:aws:iam::000000000000:role/held-operator"
  }
}

resource "aws_s3_bucket" "held" {
  bucket = "held-terraform"
}

resource "aws_s3_bucket_metadata_configuration" "held" {
  bucket = aws_s3_bucket.held.bucket
  metadata_configuration {
    journal_table_configuration {
      record_expiration {
        expiration = "DISABLED"
      }
    }
    inventory_table_configuration {
      configuration_state = "DISABLED"
    }
  }
}

resource "aws_apigatewayv2_api" "held" {
  name          = "held-api"
  protocol_type = "HTTP"
}

resource "aws_apigatewayv2_stage" "held" {
  api_id = aws_apigatewayv2_api.held.id
  name   = "live"
}

resource "aws_apigatewayv2_domain_name" "held" {
  domain_name = "held.example.com"
  domain_name_configuration {
    certificate_arn = "arn:aws:acm:us-east-1:000000000000:certificate/01234567-89ab-cdef-0123-456789abcdef"
    endpoint_type   = "REGIONAL"
    security_policy = "TLS_1_2"
  }
}

resource "aws_apigatewayv2_routing_rule" "held" {
  domain_name = aws_apigatewayv2_domain_name.held.domain_name
  priority    = 1
  condition {
    match_base_paths {
      any_of = ["orders"]
    }
  }
  action {
    invoke_api {
      api_id = aws_apigatewayv2_api.held.id
      stage  = aws_apigatewayv2_stage.held.name
    }
  }
}

resource "aws_api_gateway_domain_name" "held" {
  domain_name     = "held-private.example.com"
  certificate_arn = "arn:aws:acm:us-east-1:000000000000:certificate/01234567-89ab-cdef-0123-456789abcdef"
  endpoint_configuration {
    types = ["PRIVATE"]
  }
}

resource "aws_api_gateway_domain_name_access_association" "held" {
  access_association_source      = "vpce-0123456789abcdef0"
  access_association_source_type = "VPCE"
  domain_name_arn                = aws_api_gateway_domain_name.held.arn
}

# Not here: aws_cloudwatch_contributor_managed_insight_rule. PutManagedInsightRules and ListManagedInsightRules are held, but
# the provider then calls EnableInsightRules with the rule's name, and that operation is built: CloudWatch's own insight rules
# do not know a held managed rule, so it answers ResourceNotFoundException. Joining the two belongs to the CloudWatch service.
