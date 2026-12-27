// Words of the plugin's tool text for one Forkfile's services (#448): every tool description and every
// description inside a tool's input schema. Run by bun, from the candidate's own source:
//   bun tools/trial/tool_text.ts <plugin package dir> <services, comma-separated>
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const [dir = "", csv = ""] = process.argv.slice(2);
const services = csv === "" ? [] : csv.split(",");
const toolInputs = await import(pathToFileURL(join(dir, "src", "tool-inputs.ts")).href);

const words = (text: string): number => text.trim().split(/\s+/).filter((word) => word.length > 0).length;

function schemaDescriptions(node: unknown, out: string[] = []): string[] {
  if (Array.isArray(node)) {
    for (const item of node) schemaDescriptions(item, out);
  } else if (node !== null && typeof node === "object") {
    for (const [key, value] of Object.entries(node)) {
      if (key === "description" && typeof value === "string") out.push(value);
      else schemaDescriptions(value, out);
    }
  }
  return out;
}

const tools: Record<string, number> = {};
for (const definition of toolInputs.toolDefinitions(services)) {
  const texts = [definition.description, ...schemaDescriptions(definition.input)];
  tools[definition.name] = texts.reduce((sum: number, text: string) => sum + words(text), 0);
}
const total = Object.values(tools).reduce((sum, count) => sum + count, 0);
console.log(JSON.stringify({ words: total, tools }));
