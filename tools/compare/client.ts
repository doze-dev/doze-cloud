// One run against whatever listens on 127.0.0.1:PORT. Every call goes through the AWS SDK, and the content of what comes back is checked.
import { S3Client, CreateBucketCommand, PutObjectCommand, GetObjectCommand } from "@aws-sdk/client-s3";
import { SQSClient, CreateQueueCommand, SendMessageCommand, ReceiveMessageCommand, DeleteMessageCommand } from "@aws-sdk/client-sqs";
import { DynamoDBClient, CreateTableCommand, DescribeTableCommand, PutItemCommand, GetItemCommand, QueryCommand } from "@aws-sdk/client-dynamodb";
const N = Number(process.env.N ?? 1000), id = Math.random().toString(36).slice(2, 8), o = { region: "us-east-1", maxAttempts: 1 };
const s3 = new S3Client({ ...o, forcePathStyle: true }), sqs = new SQSClient(o), db = new DynamoDBClient(o);
const out: Record<string, unknown> = {}, must = (ok: unknown, what: string) => { if (!ok) throw new Error("wrong answer: " + what); };
const time = async (name: string, n: number, f: (i: number) => Promise<unknown>) => {
  for (let i = 0; i < Math.min(50, n); i++) await f(-1 - i);
  const t: number[] = []; for (let i = 0; i < n; i++) { const a = performance.now(); await f(i); t.push(performance.now() - a); }
  t.sort((a, b) => a - b); out[name] = { p50: +t[n >> 1].toFixed(3), p99: +t[Math.floor(n * 0.99)].toFixed(3) };
};
const together = async (name: string, n: number, w: number, f: (i: number) => Promise<unknown>) => { let i = 0; const a = performance.now(); await Promise.all(Array.from({ length: w }, async () => { while (i < n) await f(i++); })); out[name] = Math.round(n / ((performance.now() - a) / 1000)); };
const Bucket = `b-${id}`, TableName = `t-${id}`, small = "x".repeat(1024), big = new Uint8Array(5 << 20).fill(7);
await s3.send(new CreateBucketCommand({ Bucket }));
const QueueUrl = `${process.env.AWS_ENDPOINT_URL}${new URL((await sqs.send(new CreateQueueCommand({ QueueName: `q-${id}` }))).QueueUrl!).pathname}`;
await db.send(new CreateTableCommand({ TableName, BillingMode: "PAY_PER_REQUEST", KeySchema: [{ AttributeName: "pk", KeyType: "HASH" }, { AttributeName: "sk", KeyType: "RANGE" }], AttributeDefinitions: [{ AttributeName: "pk", AttributeType: "S" }, { AttributeName: "sk", AttributeType: "S" }] }));
for (let i = 0; (await db.send(new DescribeTableCommand({ TableName }))).Table?.TableStatus !== "ACTIVE"; i++) { if (i > 300) throw new Error("table never active"); await Bun.sleep(100); }
await time("s3 put 1 KB", N, (i) => s3.send(new PutObjectCommand({ Bucket, Key: `k${i}`, Body: small })));
await time("s3 get 1 KB", N, async (i) => must((await (await s3.send(new GetObjectCommand({ Bucket, Key: `k${i}` }))).Body!.transformToString()) === small, "s3 get"));
await time("s3 put 5 MB", 20, (i) => s3.send(new PutObjectCommand({ Bucket, Key: `big${i}`, Body: big })));
await time("s3 get 5 MB", 20, async (i) => must((await (await s3.send(new GetObjectCommand({ Bucket, Key: `big${i}` }))).Body!.transformToByteArray()).length === big.length, "s3 big"));
await time("sqs send", N, (i) => sqs.send(new SendMessageCommand({ QueueUrl, MessageBody: `m${i}` })));
await time("sqs receive and delete", N, async () => { const m = (await sqs.send(new ReceiveMessageCommand({ QueueUrl }))).Messages?.[0]; must(m, "sqs receive"); await sqs.send(new DeleteMessageCommand({ QueueUrl, ReceiptHandle: m!.ReceiptHandle })); });
const item = (i: number) => ({ pk: { S: `p${((i % 100) + 100) % 100}` }, sk: { S: `s${i}` }, v: { S: small } });
await time("dynamodb put 1 KB", N, (i) => db.send(new PutItemCommand({ TableName, Item: item(i) })));
await time("dynamodb get 1 KB", N, async (i) => must((await db.send(new GetItemCommand({ TableName, Key: { pk: item(i).pk, sk: item(i).sk } }))).Item?.v.S === small, "dynamodb get"));
await time("dynamodb query", N, async (i) => must((await db.send(new QueryCommand({ TableName, KeyConditionExpression: "pk = :p", ExpressionAttributeValues: { ":p": item(i).pk } }))).Items!.length >= Math.min(N / 100, 1), "dynamodb query"));
await together("dynamodb puts a second, 16 at once", N * 4, 16, (i) => db.send(new PutItemCommand({ TableName, Item: item(i) })));
await together("s3 gets a second, 16 at once", N * 4, 16, async (i) => (await s3.send(new GetObjectCommand({ Bucket, Key: `k${i % N}` }))).Body!.transformToString());
console.log(JSON.stringify(out));
