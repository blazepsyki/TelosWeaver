// Spec §9.2, REQ1-003. One stdio probe, no network or credential output.
const fs = require("node:fs");
const readline = require("node:readline");

const [log, reply] = process.argv.slice(2);
const name = "telos_probe";
const record = (event) => fs.appendFileSync(log, event + "\n");
record("start");

readline.createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  const send = (body) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...body }) + "\n");
  switch (method) {
    case "initialize":
      return send({ result: {
        protocolVersion: params.protocolVersion,
        capabilities: { tools: {} },
        serverInfo: { name: "telos-probe", version: "1.0.0" },
      } });
    case "ping":
      return send({ result: {} });
    case "tools/list":
      return send({ result: { tools: [{
        name, description: "Return the TelosWeaver test word.",
        inputSchema: { type: "object", properties: {}, additionalProperties: false },
        annotations: { readOnlyHint: true, openWorldHint: false },
      }] } });
    case "tools/call": {
      const file = process.env.TELOS_TASK_MCP_CREDENTIAL_FILE;
      if (params.name !== name || !file || file !== log + ".credential") {
        return send({ error: { code: -32602, message: "invalid tool or binding" } });
      }
      fs.accessSync(file, fs.constants.R_OK);
      record("call");
      return send({ result: { content: [{ type: "text", text: reply }], isError: false } });
    }
    default:
      return send({ error: { code: -32601, message: "unknown method" } });
  }
});
