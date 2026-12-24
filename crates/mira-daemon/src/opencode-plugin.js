// Mira for OpenCode: its questions and permission prompts on your phone, at
// the same time as in OpenCode. The first answer wins, on either side.
// Written by Mira (panel -> Apps & services -> AI). Disconnect removes it.
import { spawn } from "node:child_process"

const MIRAD = "__MIRAD__"
const WANTED = new Set([
  "question.asked", "question.replied", "question.rejected",
  "permission.asked", "permission.replied",
  "session.status", "session.idle", "session.deleted",
])

// Hands the event to Mira; resolves to its answer, or null. Never throws:
// without Mira, OpenCode simply asks on its own.
const tell = (event) =>
  new Promise((done) => {
    try {
      const p = spawn(MIRAD, ["agent", "opencode"], { stdio: ["pipe", "pipe", "ignore"], windowsHide: true })
      let out = ""
      p.on("error", () => done(null))
      p.stdin.on("error", () => {})
      p.stdout.on("data", (d) => (out += d))
      p.on("close", () => {
        try { done(out.trim() ? JSON.parse(out) : null) } catch { done(null) }
      })
      p.stdin.end(JSON.stringify(event))
    } catch { done(null) }
  })

export const Mira = async ({ client, directory }) => ({
  event: async ({ event }) => {
    if (!WANTED.has(event.type)) return
    const asked = event.type === "question.asked" ? "question" : event.type === "permission.asked" ? "permission" : null
    // Not awaited: OpenCode goes on (and shows its own box) meanwhile.
    tell({ type: event.type, properties: event.properties, cwd: directory }).then(async (a) => {
      if (!asked || !a) return
      const post = (what, body) =>
        client._client.post({
          url: `/${asked}/{requestID}/${what}`,
          path: { requestID: event.properties.id },
          headers: { "Content-Type": "application/json" },
          body,
        })
      try { await (a.reject ? post("reject", {}) : post("reply", a)) } catch {}
    })
  },
})
