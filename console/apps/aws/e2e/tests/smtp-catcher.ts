// A plain-text SMTP server for the relay's tests: it offers AUTH PLAIN, takes one login (or refuses every login while `refuse`
// is set, as a server with a wrong password does), and keeps each message's envelope. No TLS: the relay is set to `tls = none`.
import { createServer, type Server } from "node:net";

export type Caught = { from: string; to: string[]; data: string; user: string };

export type Catcher = { port: number; caught: Caught[]; refuse: boolean; stop: () => Promise<void> };

export async function catcher(user: string, password: string): Promise<Catcher> {
  const state: Catcher = { port: 0, caught: [], refuse: false, stop: async () => undefined };
  const server: Server = createServer((socket) => {
    socket.setEncoding("utf8");
    let buffer = "";
    let inData = false;
    let message: Caught = { from: "", to: [], data: "", user: "" };
    const say = (line: string) => socket.write(`${line}\r\n`);
    say("220 catcher ready");
    socket.on("data", (chunk: string) => {
      buffer += chunk;
      let at = buffer.indexOf("\r\n");
      while (at >= 0) {
        const line = buffer.slice(0, at);
        buffer = buffer.slice(at + 2);
        at = buffer.indexOf("\r\n");
        if (inData) {
          if (line === ".") {
            inData = false;
            state.caught.push(message);
            message = { from: "", to: [], data: "", user: message.user };
            say("250 kept");
          } else message.data += `${line.startsWith("..") ? line.slice(1) : line}\n`;
          continue;
        }
        const verb = line.split(" ")[0]?.toUpperCase() ?? "";
        if (verb === "EHLO" || verb === "HELO") socket.write("250-catcher\r\n250-AUTH PLAIN\r\n250 8BITMIME\r\n");
        else if (verb === "AUTH") {
          const [u, p] = Buffer.from(line.split(" ")[2] ?? "", "base64").toString("utf8").split("\0").slice(1);
          if (!state.refuse && u === user && p === password) {
            message.user = u;
            say("235 2.7.0 accepted");
          } else say("535 5.7.8 credentials refused");
        } else if (verb === "MAIL") {
          message.from = /<([^>]*)>/.exec(line)?.[1] ?? "";
          say("250 ok");
        } else if (verb === "RCPT") {
          message.to.push(/<([^>]*)>/.exec(line)?.[1] ?? "");
          say("250 ok");
        } else if (verb === "DATA") {
          inData = true;
          say("354 go on");
        } else if (verb === "QUIT") {
          say("221 bye");
          socket.end();
        } else say("250 ok");
      }
    });
    socket.on("error", () => undefined);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  state.port = typeof address === "object" && address ? address.port : 0;
  state.stop = () => new Promise<void>((resolve) => server.close(() => resolve()));
  return state;
}
