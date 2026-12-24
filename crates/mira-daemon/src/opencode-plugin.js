// Mira for OpenCode: its questions and permission prompts on your phone, at
// the same time as in OpenCode. The first answer wins, on either side. With
// "Work with AI from the phone" on in Mira, also your phone's messages.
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

// Sessions of helper agents: not the user's own.
const children = new Set()

const lastWords = async (client, id) => {
  try {
    const r = await client._client.get({ url: "/session/{id}/message", path: { id }, query: { limit: 1 } })
    return (r.data?.at(-1)?.parts ?? []).filter((p) => p.type === "text").map((p) => p.text).join("\n").slice(0, 2000)
  } catch { return "" }
}

// What the phone asks for, through OpenCode's own API.
const act = async (client, c) => {
  const post = async (url, path, body) => {
    const r = await client._client.post({ url, path, headers: { "Content-Type": "application/json" }, body })
    if (r.error || !r.response?.ok) throw new Error(r.error?.data?.message ?? r.error?.message ?? `answered ${r.response?.status}`)
    return r.data
  }
  let id = c.session
  if (c.op === "stop") await post("/session/{id}/abort", { id }, {})
  else if (c.op === "send" || c.op === "start") {
    if (c.op === "start") id = (await post("/session", {}, {})).id
    await post("/session/{id}/prompt_async", { id }, { parts: [{ type: "text", text: c.text }] })
  } else throw new Error("update Mira's plugin")
  return id
}

// A line from Mira, open as long as this window is.
const listen = (client, directory, quick = 0) => {
  const began = Date.now()
  let over = false
  const again = () => {
    if (over) return
    over = true
    const n = Date.now() - began < 5000 ? quick + 1 : 0
    // An older Mira doesn't know this: leave it be.
    if (n < 3) setTimeout(() => listen(client, directory, n), 30000).unref?.()
  }
  try {
    const p = spawn(MIRAD, ["agent", "opencode", "--listen", directory], { stdio: ["pipe", "pipe", "ignore"], windowsHide: true })
    let buf = ""
    p.on("error", again)
    p.on("close", again)
    p.stdin.on("error", () => {})
    p.stdout.on("data", (d) => {
      buf += d
      let i
      while ((i = buf.indexOf("\n")) >= 0) {
        const line = buf.slice(0, i)
        buf = buf.slice(i + 1)
        let c
        try { c = JSON.parse(line) } catch { continue }
        act(client, c).then(
          (session) => tell({ type: "mira.result", properties: { id: c.id, ok: true, session } }),
          (e) => tell({ type: "mira.result", properties: { id: c.id, ok: false, error: String(e?.message ?? e) } }),
        )
      }
    })
    // Never what keeps OpenCode running.
    for (const x of [p, p.stdin, p.stdout]) x.unref?.()
  } catch {}
}

export const Mira = async ({ client, directory }) => {
  listen(client, directory)
  return { event: (e) => onEvent(client, directory, e) }
}

const onEvent = async (client, directory, { event }) => {
  if (event.type === "session.created" && event.properties.info?.parentID) children.add(event.properties.info.id)
  if (!WANTED.has(event.type)) return
  const asked = event.type === "question.asked" ? "question" : event.type === "permission.asked" ? "permission" : null
  // Not awaited: OpenCode goes on (and shows its own box) meanwhile.
  const id = event.properties.sessionID ?? event.properties.info?.id
  const child = children.has(id)
  const said = event.type === "session.idle" && !child ? await lastWords(client, id) : undefined
  tell({ type: event.type, properties: { ...event.properties, sessionID: id }, cwd: directory, child, last_assistant_message: said }).then(async (a) => {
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
}
