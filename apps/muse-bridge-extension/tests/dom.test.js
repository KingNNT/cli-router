import { describe, expect, test } from "bun:test";
import { Window } from "happy-dom";

const D = require("../dom.js");

const page = (body, path = "/thread/new") => {
  const win = new Window({ url: `https://muse.ai${path}` });
  win.document.body.innerHTML = body;
  return win.document;
};

const bubble = (text, inner = "") =>
  `<div class="x hatch-agent-bubble-bg y">${text}${inner}</div>`;
const attachment = (n, media) =>
  `<div data-testid="hatch-chat-attachment-presentation-${n}">${media}</div>`;

describe("pageState", () => {
  test("ready when the chat input is there and the shell is hydrated", () => {
    const doc = page(`<div data-hatch-shell-hydration-state="hydrated"><textarea></textarea></div>`);
    expect(D.pageState(doc)).toBe("ready");
  });

  test("loading while hydrating or connecting", () => {
    expect(
      D.pageState(page(`<div data-hatch-shell-hydration-state="pending"><textarea></textarea></div>`)),
    ).toBe("loading");
    expect(D.pageState(page(`<textarea></textarea><p>Connecting...</p>`))).toBe("loading");
    expect(D.pageState(page(`<p>Welcome</p>`))).toBe("loading");
  });

  test("signed out on login pages", () => {
    expect(D.pageState(page(`<h1>Log in to continue</h1><button>Sign in</button>`))).toBe("signed_out");
    expect(D.pageState(page(`<h1>Welcome</h1>`, "/login"))).toBe("signed_out");
  });
});

describe("chatState", () => {
  test("counts bubbles, keeps the last reply and lists attachments", () => {
    const doc = page(
      bubble("Working on it") +
        bubble("Here's your video") +
        attachment("video-1", `<video src="blob:https://muse.ai/abc"></video>`) +
        attachment("image-2", `<img src="https://cdn.example/x.png">`),
    );
    const st = D.chatState(doc);
    expect(st.agentCount).toBe(2);
    expect(st.lastText).toBe("Here's your video");
    expect(st.generating).toBe(false);
    expect(st.attachments).toEqual([
      { tid: "hatch-chat-attachment-presentation-video-1", kind: "video", src: "blob:https://muse.ai/abc" },
      { tid: "hatch-chat-attachment-presentation-image-2", kind: "image", src: "https://cdn.example/x.png" },
    ]);
  });

  test("sees the Stop button and approval cards", () => {
    const doc = page(
      `<button aria-label="Stop generating"></button><div data-testid="hatch-inline-approval-card"></div>`,
    );
    const st = D.chatState(doc);
    expect(st.generating).toBe(true);
    expect(st.approval).toBe(true);
  });
});

describe("video detection", () => {
  test("pickVideo wants a video with a source", () => {
    expect(D.pickVideo([{ tid: "a-video", kind: "video", src: "" }])).toBeNull();
    expect(
      D.pickVideo([
        { tid: "a-image", kind: "image", src: "x.png" },
        { tid: "b-video", kind: "video", src: "blob:1" },
      ]),
    ).toEqual({ tid: "b-video", kind: "video", src: "blob:1" });
  });

  test("pendingVideo spots a video attachment still loading", () => {
    expect(D.pendingVideo([{ tid: "p-video-3", kind: "unknown", src: "" }])).toBe(true);
    expect(D.pendingVideo([{ tid: "p-image-3", kind: "unknown", src: "" }])).toBe(false);
  });

  test("links in the last bubble, best video link first", () => {
    const doc = page(
      bubble("old https://old.example/a.mp4") +
        bubble(
          "Download: https://example.com/page and https://cdn.example/final.mp4?sig=1 ",
          `<a href="https://example.com/help">help</a>`,
        ),
    );
    const links = D.lastBubbleLinks(doc);
    expect(links).toContain("https://cdn.example/final.mp4?sig=1");
    expect(links).not.toContain("https://old.example/a.mp4");
    expect(D.pickVideoUrl(links)).toBe("https://cdn.example/final.mp4?sig=1");
    expect(D.pickVideoUrl(["https://example.com/help"])).toBeNull();
  });
});

describe("hints", () => {
  test("matchesHint is case-insensitive", () => {
    expect(D.matchesHint("You have reached your Usage Limit.", D.QUOTA_HINTS)).toBe("usage limit");
    expect(D.matchesHint("all good", D.QUOTA_HINTS)).toBeNull();
  });

  test("quotaHit only counts a finished reply", () => {
    expect(D.quotaHit({ generating: false, lastText: "Out of credits" })).toBe("out of credits");
    expect(D.quotaHit({ generating: true, lastText: "Out of credits" })).toBeNull();
  });
});

describe("videoPrompt", () => {
  test("adds aspect ratio and length hints", () => {
    expect(D.videoPrompt({ prompt: "a cat surfing" })).toBe("Generate a video: a cat surfing");
    expect(D.videoPrompt({ prompt: "a cat", aspect_ratio: "16:9", duration_seconds: 8 })).toBe(
      "Generate a video (aspect ratio 16:9, 8 seconds long): a cat",
    );
    expect(D.videoPrompt({ prompt: "a cat", duration_seconds: 5 })).toBe(
      "Generate a video (5 seconds long): a cat",
    );
  });
});

describe("approvals and sending", () => {
  test("denyApprovals clicks Deny", () => {
    const doc = page(
      `<div data-testid="hatch-inline-approval-card"><button>Allow</button><button>Deny</button></div>`,
    );
    let clicked = "";
    for (const b of doc.querySelectorAll("button")) b.addEventListener("click", () => (clicked = b.textContent));
    expect(D.denyApprovals(doc)).toBe(1);
    expect(clicked).toBe("Deny");
  });

  test("findSendButton matches aria-label or test id", () => {
    expect(D.findSendButton(page(`<button aria-label="Send message"></button>`))).not.toBeNull();
    expect(D.findSendButton(page(`<button data-testid="composer-submit"></button>`))).not.toBeNull();
    expect(D.findSendButton(page(`<button aria-label="Attach"></button>`))).toBeNull();
  });
});

describe("bytes", () => {
  test("chunk splits into pieces of at most the size", () => {
    const parts = D.chunk(new Uint8Array(10), 4);
    expect(parts.map((p) => p.length)).toEqual([4, 4, 2]);
    expect(D.chunk(new Uint8Array(0), 4)).toEqual([]);
  });

  test("base64 round trip", () => {
    const bytes = new Uint8Array([0, 1, 2, 250, 255]);
    expect(D.toBase64(bytes)).toBe("AAEC+v8=");
    expect([...D.fromBase64("AAEC+v8=")]).toEqual([...bytes]);
  });
});
