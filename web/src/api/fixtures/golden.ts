/** Read answers of the reference server recorded for the parity tests. Tests only. */
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

interface Exchange {
  label: string;
  request: { target: string };
  response: { status: number; headers: [string, string][]; body: { text?: string } };
}

const folder = fileURLToPath(new URL("../../../../parity/rest/golden/", import.meta.url));

/** The answers of one recorded case, by label. */
export function golden(name: string) {
  const { exchanges } = JSON.parse(readFileSync(folder + name + ".json", "utf8")) as {
    exchanges: Exchange[];
  };
  return new Map(
    exchanges.map(({ label, request, response }) => [
      label,
      {
        target: request.target,
        status: response.status,
        contentType: response.headers.find(([name]) => name === "content-type")?.[1] ?? "",
        body: response.body.text ?? "",
      },
    ]),
  );
}
