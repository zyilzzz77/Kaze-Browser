<script lang="ts" module>
  import claudeCode from "./marks/claude-code.svg?no-inline";
  import claude from "./marks/claude.svg?no-inline";
  import codex from "./marks/codex.svg?no-inline";
  import cursor from "./marks/cursor.svg?no-inline";
  import vscode from "./marks/vscode.svg?no-inline";
  import antigravity from "./marks/antigravity.svg?no-inline";
  import opencode from "./marks/opencode.svg?no-inline";
  import devin from "./marks/devin.svg?no-inline";
  import kiro from "./marks/kiro.svg?no-inline";
  import commandCode from "./marks/command-code.svg?no-inline";
  import gemini from "./marks/gemini.svg?no-inline";
  import qwen from "./marks/qwen.svg?no-inline";
  import copilot from "./marks/copilot.svg?no-inline";
  import codebuddy from "./marks/codebuddy.svg?no-inline";
  import workbuddy from "./marks/workbuddy.svg?no-inline";
  import zed from "./marks/zed.svg?no-inline";
  import windsurf from "./marks/windsurf.svg?no-inline";
  import cline from "./marks/cline.svg?no-inline";
  import rooCode from "./marks/roo-code.svg?no-inline";
  import kiloCode from "./marks/kilo-code.svg?no-inline";
  import hermes from "./marks/hermes.svg?no-inline";
  import type { AgentKey } from "./agents";

  /** The agents' own marks, unchanged, from Lobe Icons (MIT, Copyright (c) 2023
   *  LobeHub), and Zed's and VS Code's from Devicon (MIT, Copyright (c) 2015
   *  konpa). See marks/LICENSE. */
  const MARKS: Readonly<Record<AgentKey, string>> = {
    "claude-code": claudeCode,
    claude,
    codex,
    cursor,
    vscode,
    antigravity,
    opencode,
    devin,
    kiro,
    "command-code": commandCode,
    gemini,
    qwen,
    copilot,
    codebuddy,
    workbuddy,
    zed,
    windsurf,
    cline,
    "roo-code": rooCode,
    "kilo-code": kiloCode,
    hermes,
  };
  /** Drawn in one colour, which is the ink around them. */
  const INK: ReadonlySet<AgentKey> = new Set([
    "cursor",
    "opencode",
    "command-code",
    "copilot",
    "windsurf",
    "cline",
    "roo-code",
    "kilo-code",
    "hermes",
  ]);
</script>

<script lang="ts">
  import { CursorInWindowIcon } from "@hugeicons/core-free-icons";
  import type { IconSvgElement } from "@hugeicons/svelte";
  import Icon from "../Icon/Icon.svelte";
  import { agentKey } from "./agents";

  /** An agent's own mark, known by its name or id, and a plain glyph for one
   *  that is not known. Decoration only: the name always stands beside it or
   *  labels the button that holds it. */
  let {
    name,
    size = 16,
    fallback = CursorInWindowIcon,
  }: { name: string; size?: number; fallback?: IconSvgElement } = $props();
  let key = $derived(agentKey(name));
</script>

{#if key === null}<Icon icon={fallback} {size} />{:else if INK.has(key)}<span
    class="ink"
    data-agent-mark={key}
    style:--size={`${size}px`}
    style:--mark={`url("${MARKS[key]}")`}
    aria-hidden="true"
  ></span>{:else}<img
    data-agent-mark={key}
    src={MARKS[key]}
    width={size}
    height={size}
    alt=""
    draggable="false"
  />{/if}

<style>
  .ink {
    display: block;
    flex: none;
    inline-size: var(--size);
    block-size: var(--size);
    background: currentcolor;
    mask: var(--mark) center / contain no-repeat;
  }

  img {
    display: block;
    flex: none;
    object-fit: contain;
  }

  @media (forced-colors: active) {
    .ink {
      background: CanvasText;
      forced-color-adjust: none;
    }
  }
</style>
