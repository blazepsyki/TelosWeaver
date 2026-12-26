// 저장소 루트의 schemas/*.schema.json(Rust telos-schema에서 생성)으로 TypeScript 타입을 만듭니다 (Spec §3.4).
// 생성물(src/generated/)은 커밋하지 않으며 손으로 수정하지 않습니다.

import { mkdir, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { compile } from "json-schema-to-typescript";

const schemasDir = fileURLToPath(new URL("../../schemas/", import.meta.url));
const outDir = fileURLToPath(new URL("../src/generated/", import.meta.url));

await rm(outDir, { recursive: true, force: true });
await mkdir(outDir, { recursive: true });

const names = [];
for (const file of (await readdir(schemasDir))
  .filter((f) => f.endsWith(".schema.json"))
  .sort()) {
  const name = basename(file, ".schema.json");
  const schema = JSON.parse(await readFile(join(schemasDir, file), "utf8"));
  const ts = await compile(schema, name, {
    bannerComment: `/* 자동 생성: schemas/${file}. 직접 수정하지 마세요. */`,
    additionalProperties: false,
  });
  await writeFile(join(outDir, `${name}.ts`), ts);
  names.push(name);
}

// Runtime discriminants come from the same schema as the generated DTOs.
const eventSchema = JSON.parse(
  await readFile(join(schemasDir, "ProviderEvent.schema.json"), "utf8"),
);
const eventKinds = eventSchema.$defs?.ProviderEventKind?.enum;
if (
  !Array.isArray(eventKinds) ||
  !eventKinds.every((kind) => typeof kind === "string")
) {
  throw new Error("ProviderEventKind schema enum is missing");
}
await writeFile(
  join(outDir, "eventKinds.ts"),
  `// Generated from ProviderEvent.schema.json. Do not edit.\nexport const eventKinds = ${JSON.stringify(eventKinds)} as const;\n`,
);

const journalSchema = JSON.parse(
  await readFile(join(schemasDir, "JournalEntry.schema.json"), "utf8"),
);
const journalKindDef = journalSchema.$defs?.JournalKind;
const journalKinds = [];
if (Array.isArray(journalKindDef?.enum)) {
  journalKinds.push(...journalKindDef.enum);
} else if (Array.isArray(journalKindDef?.oneOf)) {
  for (const branch of journalKindDef.oneOf) {
    if (typeof branch?.const === "string") journalKinds.push(branch.const);
    else if (Array.isArray(branch?.enum)) journalKinds.push(...branch.enum);
  }
}
if (
  journalKinds.length === 0 ||
  !journalKinds.every((kind) => typeof kind === "string")
) {
  throw new Error("JournalKind schema enum is missing");
}
await writeFile(
  join(outDir, "journalKinds.ts"),
  `// Generated from JournalEntry.schema.json. Do not edit.\nexport const journalKinds = ${JSON.stringify(journalKinds)} as const;\n`,
);

const rnSendSchema = JSON.parse(
  await readFile(join(schemasDir, "ApiRnSendResult.schema.json"), "utf8"),
);
const receiptStatuses = rnSendSchema.$defs?.DeliveryReceiptStatus?.enum;
if (
  !Array.isArray(receiptStatuses) ||
  receiptStatuses.length === 0 ||
  !receiptStatuses.every((status) => typeof status === "string")
) {
  throw new Error("DeliveryReceiptStatus schema enum is missing");
}
await writeFile(
  join(outDir, "receiptStatuses.ts"),
  `// Generated from ApiRnSendResult.schema.json. Do not edit.\nexport const receiptStatuses = ${JSON.stringify(receiptStatuses)} as const;\n`,
);
console.log(
  `generated ${names.length} contract files, event kinds, journal kinds, and receipt statuses: ${names.join(", ")}`,
);
