//! `AWS::ApiGatewayV2::*` and `AWS::ApiGateway::*` with API Gateway itself beside CloudFormation.

use serde_json::{Value, json};

use super::World;

/// The API a stack made, as API Gateway holds it: its id.
async fn api_of(w: &World, stack: &str, logical: &str) -> String {
    let d = w
        .cfn(
            "DescribeStackResource",
            json!({"StackName": stack, "LogicalResourceId": logical}),
        )
        .await
        .unwrap();
    d["StackResourceDetail"]["PhysicalResourceId"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn http_api(uri: &str) -> Value {
    json!({"Resources": {
        "Api": {"Type": "AWS::ApiGatewayV2::Api", "Properties": {"Name": "orders", "ProtocolType": "HTTP",
            "CorsConfiguration": {"AllowOrigins": ["*"]}, "Tags": {"Team": "checkout"}}},
        "Call": {"Type": "AWS::ApiGatewayV2::Integration", "Properties": {"ApiId": {"Ref": "Api"},
            "IntegrationType": "HTTP_PROXY", "IntegrationMethod": "GET", "IntegrationUri": uri, "PayloadFormatVersion": "1.0",
            "ResponseParameters": {"200": {"ResponseParameters": [{"Destination": "append:header.X-Shop", "Source": "market"}]}}}},
        "Get": {"Type": "AWS::ApiGatewayV2::Route", "Properties": {"ApiId": {"Ref": "Api"}, "RouteKey": "GET /orders",
            "Target": {"Fn::Join": ["/", ["integrations", {"Ref": "Call"}]]}}},
        "Live": {"Type": "AWS::ApiGatewayV2::Stage", "Properties": {"ApiId": {"Ref": "Api"}, "StageName": "$default",
            "AutoDeploy": true, "StageVariables": {"Shelf": "A"}}}}})
}

#[tokio::test]
async fn an_http_api_is_made_changed_and_deleted_with_its_parts() {
    let w = World::new();
    let status = w
        .create("http", http_api("http://127.0.0.1:9/a"), &[])
        .await;
    assert_eq!(status, "CREATE_COMPLETE");
    let id = api_of(&w, "http", "Api").await;
    let get = |op: &'static str, body: Value| w.call("apigatewayv2", op, body);
    let api = get("GetApi", json!({"ApiId": id})).await.unwrap();
    assert_eq!(api["name"], "orders");
    assert_eq!(api["corsConfiguration"]["allowOrigins"], json!(["*"]));
    assert_eq!(
        api["tags"]["Team"], "checkout",
        "a tag's name is the person's"
    );
    let routes = get("GetRoutes", json!({"ApiId": id})).await.unwrap();
    assert_eq!(routes["items"][0]["routeKey"], "GET /orders");
    let calls = get("GetIntegrations", json!({"ApiId": id})).await.unwrap();
    assert_eq!(calls["items"][0]["integrationUri"], "http://127.0.0.1:9/a");
    assert_eq!(
        calls["items"][0]["responseParameters"],
        json!({"200": {"append:header.X-Shop": "market"}})
    );
    let stage = get("GetStage", json!({"ApiId": id, "StageName": "$default"}))
        .await
        .unwrap();
    assert_eq!(stage["stageVariables"], json!({"Shelf": "A"}));

    let change = http_api("http://127.0.0.1:9/b").to_string();
    w.cfn(
        "UpdateStack",
        json!({"StackName": "http", "TemplateBody": change}),
    )
    .await
    .unwrap();
    assert_eq!(w.settle("http").await, "UPDATE_COMPLETE");
    let calls = get("GetIntegrations", json!({"ApiId": id})).await.unwrap();
    assert_eq!(calls["items"][0]["integrationUri"], "http://127.0.0.1:9/b");

    w.cfn("DeleteStack", json!({"StackName": "http"}))
        .await
        .unwrap();
    w.settle("http").await;
    assert!(
        get("GetApi", json!({"ApiId": id})).await.is_err(),
        "no API is left behind"
    );
}

#[tokio::test]
async fn an_http_api_that_fails_part_way_leaves_nothing() {
    let w = World::new();
    let mut t = http_api("http://127.0.0.1:9/a");
    t["Resources"]["Bad"] = json!({"Type": "AWS::SNS::Topic", "DependsOn": "Live", "Properties": {"TopicName": "never",
        "Subscription": [{"Protocol": "carrier-pigeon", "Endpoint": "loft"}]}});
    assert_eq!(w.create("half", t, &[]).await, "ROLLBACK_COMPLETE");
    let left = w.call("apigatewayv2", "GetApis", json!({})).await.unwrap();
    assert_eq!(left["items"], json!([]));
}

#[tokio::test]
async fn an_api_is_imported_and_reimported_as_a_sam_http_api_is() {
    let w = World::new();
    let t = |path: &str| {
        let mut paths = serde_json::Map::new();
        paths.insert(path.to_owned(), json!({"get": {"x-amazon-apigateway-integration": {"type": "http_proxy",
            "httpMethod": "GET", "uri": "http://127.0.0.1:9/", "payloadFormatVersion": "1.0"}, "responses": {}}}));
        json!({"Resources": {"Api": {"Type": "AWS::ApiGatewayV2::Api", "Properties": {"Body": {"openapi": "3.0.1",
            "info": {"title": "shop", "version": "1.0"}, "paths": paths}}}}})
    };
    assert_eq!(w.create("sam", t("/a"), &[]).await, "CREATE_COMPLETE");
    let id = api_of(&w, "sam", "Api").await;
    w.cfn(
        "UpdateStack",
        json!({"StackName": "sam", "TemplateBody": t("/b").to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(w.settle("sam").await, "UPDATE_COMPLETE");
    let routes = w
        .call("apigatewayv2", "GetRoutes", json!({"ApiId": id}))
        .await
        .unwrap();
    assert_eq!(routes["items"][0]["routeKey"], "GET /b", "{routes}");
}

#[tokio::test]
async fn a_rest_api_has_its_integration_and_its_stages_variables_as_the_template_names_them() {
    let w = World::new();
    let t = json!({"Resources": {
        "Api": {"Type": "AWS::ApiGateway::RestApi", "Properties": {"Name": "rest"}},
        "M": {"Type": "AWS::ApiGateway::Method", "Properties": {"RestApiId": {"Ref": "Api"},
            "ResourceId": {"Fn::GetAtt": ["Api", "RootResourceId"]}, "HttpMethod": "GET", "AuthorizationType": "NONE",
            "MethodResponses": [{"StatusCode": "200"}],
            "Integration": {"Type": "HTTP", "IntegrationHttpMethod": "POST", "Uri": "http://127.0.0.1:9/",
                "RequestTemplates": {"application/json": "{}"}, "IntegrationResponses": [{"StatusCode": "200"}]}}},
        "D": {"Type": "AWS::ApiGateway::Deployment", "DependsOn": "M", "Properties": {"RestApiId": {"Ref": "Api"}}},
        "S": {"Type": "AWS::ApiGateway::Stage", "Properties": {"RestApiId": {"Ref": "Api"}, "DeploymentId": {"Ref": "D"},
            "StageName": "dev", "Variables": {"TableName": "orders"}}}}});
    let status = w.create("rest", t, &[]).await;
    let e = w
        .cfn("DescribeStackEvents", json!({"StackName": "rest"}))
        .await
        .unwrap();
    assert_eq!(status, "CREATE_COMPLETE", "{e}");
    let id = api_of(&w, "rest", "Api").await;
    let resources = w
        .call(
            "apigateway",
            "GetResources",
            json!({"restApiId": id, "embed": ["methods"]}),
        )
        .await
        .unwrap();
    let method = &resources["item"][0]["resourceMethods"]["GET"];
    assert_eq!(
        method["methodIntegration"]["httpMethod"], "POST",
        "{method}"
    );
    let stage = w
        .call(
            "apigateway",
            "GetStage",
            json!({"restApiId": id, "stageName": "dev"}),
        )
        .await
        .unwrap();
    assert_eq!(stage["variables"], json!({"TableName": "orders"}));
}
