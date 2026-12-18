#!/usr/bin/env python3
"""The agent workflow from docs/Agent-workflow.md, run as a real MCP client.

It starts `cueframe mcp` (the stdio adapter an MCP client such as Claude Code runs), talks
JSON-RPC to the open Cueframe Studio, and on the rough-cut fixture project inspects picture and
sound, proposes a cut in a draft, checks it, revises it, renders and inspects a preview, and
leaves the draft for the person to accept. Standard library only.

    python3 scripts/agent_workflow.py [path/to/cueframe]
"""

import json
import subprocess
import sys
import time

S = 1_000_000


class Studio:
    def __init__(self, binary):
        self.process = subprocess.Popen(
            [binary, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        )
        self.next_id = 0
        self.request("initialize", {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "agent-workflow", "version": "1"},
        })
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        self.handle = None
        self.handle = self.tool("connect")["handle"]

    def send(self, message):
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def request(self, method, params):
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        while True:
            line = self.process.stdout.readline()
            if not line:
                sys.exit("The MCP adapter closed. Is Cueframe Studio open?")
            answer = json.loads(line)
            if answer.get("id") == self.next_id:
                if "error" in answer:
                    raise RuntimeError(answer["error"])
                return answer["result"]

    def tool(self, name, **arguments):
        if self.handle:
            arguments["handle"] = self.handle
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        if result.get("isError"):
            raise RuntimeError(f"{name}: {result['content'][0]['text']}")
        return result["structuredContent"]

    def job(self, name, **arguments):
        """Starts a job and waits for it. Returns the job, done or failed: never assumes success."""
        job = self.tool(name, **arguments)["job"]
        while True:
            state = self.tool("get_job", job=job)
            if state["state"] in ("done", "failed", "cancelled"):
                return state
            time.sleep(0.2)


def step(text):
    print(f"\n== {text}")


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 else "target/debug/cueframe"
    studio = Studio(binary)
    project = studio.tool("get_project")
    print(f"Connected to “{project['title']}”, {project['duration_us'] / S:.1f} s")

    step("Inspect sound and picture")
    sound = studio.job("analyze_audio")
    if sound["state"] != "done":
        sys.exit(f"Sound check failed: {sound.get('error')}")
    print(f"Loudness {sound['result']['integrated_lufs']:.1f} LUFS, "
          f"{len(sound['result']['pauses'])} pauses")
    picture = studio.job("analyze_video")
    if picture["state"] != "done":
        sys.exit(f"Picture check failed: {picture.get('error')}")
    cuts = [o for o in picture["result"]["observations"] if o["kind"] == "cut"]
    print("Cuts at " + ", ".join(f"{o['end_us'] / S:.2f} s" for o in cuts))
    if len(cuts) < 2:
        sys.exit("Expected the rough-cut fixture (red, green, blue). See docs/Agent-workflow.md.")
    middle = (cuts[0]["end_us"] // (S // 10) * (S // 10), cuts[1]["end_us"] // (S // 10) * (S // 10))

    step("Propose: lift the middle shot in a draft")
    draft = studio.tool("create_draft")
    draft_id = draft["draft"]
    applied = studio.tool("apply_edits", draft=draft_id, expected_revision=draft["draft_revision"],
                          commands=[{"command": "lift_range", "start_us": middle[0],
                                     "end_us": middle[1]}])
    first = applied["proposal"]

    step("Check the draft")
    checked = studio.tool("check_edit", draft=draft_id)
    for finding in checked["findings"]:
        print(f"  {finding['severity']}: {finding['message']} at {finding['start_us'] / S:.2f} s")
    gaps = [f for f in checked["findings"] if f["check"] == "gap"]

    if gaps:
        step("Revise: reject the lift and close the gap with a ripple delete")
        studio.tool("decide_proposal", draft=draft_id, proposal=first, decision="reject")
        revision = studio.tool("get_draft", draft=draft_id)["draft_revision"]
        studio.tool("apply_edits", draft=draft_id, expected_revision=revision,
                    commands=[{"command": "ripple_delete", "start_us": middle[0],
                               "end_us": middle[1]}])
        checked = studio.tool("check_edit", draft=draft_id)
        print(f"  {checked['errors']} errors, {checked['warnings']} warnings")
    if checked["export_blocked"]:
        print("The draft would not export. It is kept for you to inspect; nothing was rendered.")
        return

    step("Render a preview and look at it")
    rendered = studio.job("render_preview", draft=draft_id, start_us=0, end_us=2 * S, width=160)
    if rendered["state"] != "done":
        print(f"Rendering failed: {rendered.get('error')}. The draft is kept for you to inspect.")
        return
    fetched = studio.tool("fetch_render", job=rendered["job"])
    print(f"Preview: {fetched.get('file', 'rendered')} ({len(fetched['base64']) * 3 // 4} bytes)")
    look = studio.job("analyze_video", draft=draft_id)
    print(f"The draft now runs {look['result']['end_us'] / S:.1f} s")

    step("Present for approval")
    presented = studio.tool("get_draft", draft=draft_id)
    print(f"Draft {draft_id}: {len(presented['proposals'])} proposals, "
          f"{presented['changes']['duration_delta_us'] / S:+.1f} s, "
          f"can accept: {presented['can_promote']}")
    for proposal in presented["proposals"]:
        print(f"  {proposal['status']}: " + "; ".join(
            c["description"] for s in proposal["changes"]["scenes"] for c in s["changes"]))
    print("Review it in Studio: Review on the draft chip, then Accept or Discard.")


if __name__ == "__main__":
    main()
