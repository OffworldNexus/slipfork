const http = require("node:http");
const { QUOTES } = require("./lib/quotes");

const port = Number(process.argv[process.argv.indexOf("--port") + 1]) || 3000;

const server = http.createServer((req, res) => {
  const send = (status, body) => {
    res.writeHead(status, { "content-type": "application/json" });
    res.end(JSON.stringify(body));
  };
  if (req.url === "/") return send(200, { app: "quotes" });
  if (req.url === "/quotes") return send(200, QUOTES);
  if (req.url === "/health") return send(200, { ok: true });
  return send(404, { error: "not found" });
});

server.listen(port, "0.0.0.0", () => console.log(`quotes listening on ${port}`));
