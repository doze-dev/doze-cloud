"""DynamoDB global secondary indexes with multi-attribute keys, and vector indexes, through boto3.

Neither is recorded yet: both run UNVERIFIED (boto3 drives every call, and the
scenario's own assertions hold) until a run with CONFORMANCE_AWS_ACCOUNT records them.
"""

FAST = {"Delay": 1, "MaxAttempts": 120}
WEATHER = ("ItemCount", "TableSizeBytes", "IndexSizeBytes")
STATUS = ("TableStatus", "IndexStatus")


def s(v):
    return {"S": v}


def n(v):
    return {"N": str(v)}


def test_multi_attribute_gsi_key(client, names, cleanup, snapshot, eventually):
    ddb = client("dynamodb")
    name = names("table")
    created = ddb.create_table(
        TableName=name, BillingMode="PAY_PER_REQUEST",
        KeySchema=[{"AttributeName": "pk", "KeyType": "HASH"}],
        AttributeDefinitions=[{"AttributeName": "pk", "AttributeType": "S"},
                              {"AttributeName": "tid", "AttributeType": "S"},
                              {"AttributeName": "region", "AttributeType": "S"},
                              {"AttributeName": "bracket", "AttributeType": "S"},
                              {"AttributeName": "round", "AttributeType": "N"}],
        GlobalSecondaryIndexes=[{
            "IndexName": "by-round",
            "KeySchema": [{"AttributeName": "tid", "KeyType": "HASH"},
                          {"AttributeName": "region", "KeyType": "HASH"},
                          {"AttributeName": "bracket", "KeyType": "RANGE"},
                          {"AttributeName": "round", "KeyType": "RANGE"}],
            "Projection": {"ProjectionType": "ALL"},
        }])
    cleanup(ddb.delete_table, TableName=name)
    ddb.get_waiter("table_exists").wait(TableName=name, WaiterConfig=FAST)
    snapshot.match("create", created, drop=WEATHER + STATUS)
    snapshot.match("describe", ddb.describe_table(TableName=name), drop=WEATHER + STATUS)

    rows = [("m1", "eu", "upper", 2), ("m2", "eu", "upper", 10), ("m3", "eu", "lower", 1),
            ("m4", "us", "upper", 1)]
    for pk, region, bracket, rnd in rows:
        ddb.put_item(TableName=name, Item={
            "pk": s(pk), "tid": s("t1"), "region": s(region), "bracket": s(bracket), "round": n(rnd)})
    ddb.put_item(TableName=name, Item={"pk": s("m5"), "tid": s("t1"), "region": s("eu")})  # sparse

    names_ = {"#t": "tid", "#r": "region", "#b": "bracket", "#n": "round"}
    both = {":t": s("t1"), ":r": s("eu")}

    def query(expr, values, **kw):
        return ddb.query(TableName=name, IndexName="by-round", KeyConditionExpression=expr,
                         ExpressionAttributeNames={k: v for k, v in names_.items() if k in expr},
                         ExpressionAttributeValues=values, **kw)

    def partition():
        r = query("#t = :t AND #r = :r", both)
        assert r["Count"] == 3, f"{r['Count']} of 3 in the index so far"
        return r

    # Sorted as a tuple: bracket first, then round as a number (2 before 10).
    got = eventually(partition)
    assert [i["pk"]["S"] for i in got["Items"]] == ["m3", "m1", "m2"]
    snapshot.match("query-partition", got)
    snapshot.match("query-first-sort-equal-second-range", query(
        "#t = :t AND #r = :r AND #b = :b AND #n >= :n", {**both, ":b": s("upper"), ":n": n(2)}))
    snapshot.match("query-first-sort-begins-with", query(
        "#t = :t AND #r = :r AND begins_with(#b, :b)", {**both, ":b": s("up")}, ScanIndexForward=False))
    snapshot.error("missing-a-partition-attribute", lambda: query("#t = :t", {":t": s("t1")}))
    snapshot.error("skipping-a-sort-attribute", lambda: query(
        "#t = :t AND #r = :r AND #n = :n", {**both, ":n": n(2)}))
    snapshot.error("inequality-not-last", lambda: query(
        "#t = :t AND #r = :r AND #b > :b AND #n = :n", {**both, ":b": s("a"), ":n": n(2)}))


def test_multi_attribute_gsi_refusals(client, names, cleanup, snapshot):
    ddb = client("dynamodb")
    attrs = [{"AttributeName": a, "AttributeType": "S"} for a in ("pk", "a", "b", "c", "d", "e")]

    def create(schema):
        return ddb.create_table(
            TableName=names("table"), BillingMode="PAY_PER_REQUEST", AttributeDefinitions=attrs,
            KeySchema=[{"AttributeName": "pk", "KeyType": "HASH"}],
            GlobalSecondaryIndexes=[{"IndexName": "ix-1", "KeySchema": schema,
                                     "Projection": {"ProjectionType": "KEYS_ONLY"}}])

    hashes = [{"AttributeName": a, "KeyType": "HASH"} for a in ("a", "b", "c", "d", "e")]
    snapshot.error("five-partition-attributes", lambda: create(hashes))
    snapshot.error("attribute-twice", lambda: create(
        [{"AttributeName": "a", "KeyType": "HASH"}, {"AttributeName": "a", "KeyType": "HASH"}]))


def test_vector_index_search(client, names, cleanup, snapshot, eventually):
    ddb = client("dynamodb")
    name = names("table")
    created = ddb.create_table(
        TableName=name, BillingMode="PAY_PER_REQUEST",
        KeySchema=[{"AttributeName": "pk", "KeyType": "HASH"}],
        AttributeDefinitions=[{"AttributeName": "pk", "AttributeType": "S"},
                              {"AttributeName": "cat", "AttributeType": "S"}],
        VectorIndexes=[{
            "IndexName": "by-look", "VectorAttribute": {"AttributeName": "look"},
            "Dimensions": 3, "DistanceFunction": "COSINE",
            "SearchSchema": [{"AttributeName": "cat", "SearchSchemaElementType": "HASH"}],
            "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": ["title"]},
        }])
    cleanup(ddb.delete_table, TableName=name)
    ddb.get_waiter("table_exists").wait(TableName=name, WaiterConfig=FAST)
    snapshot.match("create", created, drop=WEATHER + STATUS + ("VectorIndexStatus",))

    def vec(xs):
        return {"L": [n(x) for x in xs]}

    for pk, cat, title, look in [("a", "toys", "Kite", [1, 0, 0]), ("b", "toys", "Yo-yo", [0.9, 0.1, 0]),
                                 ("c", "toys", "Ball", [0, 1, 0]), ("d", "books", "Atlas", [1, 0, 0])]:
        ddb.put_item(TableName=name, Item={"pk": s(pk), "cat": s(cat), "title": s(title), "look": vec(look)})

    search = dict(TableName=name, IndexName="by-look", SearchVector=[n(1), n(0), n(0)],
                  SearchConditionExpression="#c = :c", ExpressionAttributeNames={"#c": "cat"},
                  ExpressionAttributeValues={":c": s("toys")})

    def ranked():
        r = ddb.search_vectors(**search, TopK=2)
        assert len(r["SearchResults"]) == 2, f"{len(r['SearchResults'])} of 2 so far"
        return r

    got = eventually(ranked, timeout=1800)
    assert [r["Item"]["pk"]["S"] for r in got["SearchResults"]] == ["a", "b"]
    snapshot.match("search", got, drop=("ConsumedCapacity",))
    snapshot.error("wrong-dimensions", lambda: ddb.search_vectors(**{**search, "SearchVector": [n(1)]}, TopK=1))
    snapshot.error("absent-index", lambda: ddb.search_vectors(**{**search, "IndexName": "absent"}, TopK=1))
