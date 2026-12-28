#!/bin/bash
# Status line for Claude Code and the Antigravity CLI (agy): session short code, current model
# with its thinking effort, context window fill, and plan usage. Both pass the same JSON shape on stdin; agy marks its
# payload with "product": "antigravity" and reports quota buckets instead of rate_limits.
# Claude Code: chained after tachi-noti in ~/.claude/settings.json (symlink ~/.claude/statusline/context-usage.sh here):
#   "command": "tachi-noti statusline --chain ~/.claude/statusline/context-usage.sh"
# agy: called directly from ~/.gemini/antigravity-cli/settings.json (no tachi-noti stage; the
# capture stage only understands Claude Code's rate_limits):
#   "statusLine": { "type": "command", "command": "bash ~/.claude/statusline/context-usage.sh", "enabled": true }
# Reads only the JSON Claude Code passes on stdin plus Claude Code's own session registry
# (<config dir>/sessions/*.json, which holds the name other sessions use to message this one);
# no API calls, one jq call per refresh.
# TACHI_LOAD_WARNING, set by the tachi-noti stage only while this session uses a lot of memory or
# CPU (needs tachi-bar running), is shown in red right after the short code.
# Short code: the hex suffix of a derived name ("kickstart-one-61" -> "61"); a renamed or
# auto-titled session shows its whole name. Nothing is shown when the registry has no entry for this session.
# In agy the short code is the first 8 characters of conversation_id, the ID /resume accepts.
# ctx % is tokens in context over the model's full window (falls back to Claude Code's own
# used_percentage only when the token counts are missing).
# Colours: under 30% green, 30-60% yellow, over 60% red (a starting point, tune to taste).

sessions_dir="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/sessions"

# Find this session's registry entry without process substitution: Git Bash on Windows
# cannot hand /dev/fd paths to the native jq.exe. The entry goes in as a string and is
# parsed with try, so a registry file caught mid-write never takes the whole line down.
input=$(cat)
sid=""
if [[ $input =~ \"product\"[[:space:]]*:[[:space:]]*\"antigravity\" ]]; then
  :  # agy: no Claude Code registry to look up
elif [[ $input =~ \"session_id\"[[:space:]]*:[[:space:]]*\"([^\"]+)\" ]]; then
  sid=${BASH_REMATCH[1]}
fi
reg=""
if [ -n "$sid" ]; then
  f=$(grep -l -F "$sid" "$sessions_dir"/*.json 2>/dev/null | head -n 1)
  [ -n "$f" ] && reg=$(cat "$f" 2>/dev/null)
fi

printf '%s' "$input" | jq -r --arg reg "$reg" '
  def pct: if . == null then null else (. | floor) end;
  def colour(p): if p == null then "\u001b[2m"
                 elif p >= 60 then "\u001b[31m"
                 elif p >= 30 then "\u001b[33m"
                 else "\u001b[32m" end;
  def human: if . >= 1000000 then "\((. / 100000 | floor) / 10)M"
             elif . >= 1000 then "\(. / 1000 | floor)k"
             else "\(.)" end;
  def reset_in(ts): if ts == null then "" else
      ((ts - now) / 60 | floor) as $m
      | if $m < 0 then ""
        elif $m >= 1440 then " \($m / 1440 | floor)d\($m % 1440 / 60 | floor)h"
        elif $m >= 60 then " \($m / 60 | floor)h\($m % 60)m" else " \($m)m" end
    end;

  # agy quota bucket key -> label: "gemini-weekly" -> "7d"; unknown keys show as they are.
  def bucket_label: if test("weekly$") then "7d" elif test("daily$") then "1d"
                    elif test("(5h|five.?hour)$") then "5h" else . end;

  (.product == "antigravity") as $agy
  | .session_id as $sid
  | ($reg | if . == "" then null else (try fromjson catch null) end
      | if type == "object" and $sid != null and .sessionId == $sid then . else null end) as $entry
  | ( if $entry == null or ($entry.name // "") == "" then null
      elif $entry.nameSource == "derived" and ($entry.name | test("-[0-9a-f]+$"))
        then ($entry.name | capture("-(?<c>[0-9a-f]+)$").c)
      else $entry.name end ) as $cc_code
  | ( if $agy then ((.conversation_id // "") | if . == "" then null else .[0:8] end)
      else $cc_code end ) as $code
  | (.model.display_name // .model.id // null) as $model
  # Bracket after the model: thinking effort, plus "fast" while /fast is on
  # ("Opus 5.5(high - fast)", "Opus 5.5(fast)"); left off when neither is reported.
  | ([ (.effort.level // empty), (if .fast_mode == true then "fast" else empty end) ]
      | if length == 0 then null else join(" - ") end) as $effort
  # agy reports a 0 window for a moment while a resumed conversation loads: treat it as unknown.
  | (.context_window.context_window_size // null | if . == 0 then null else . end) as $size
  | ((.context_window.current_usage // null)
      | if . == null then null
        else (.input_tokens // 0) + (.cache_creation_input_tokens // 0) + (.cache_read_input_tokens // 0) end) as $used
  # Percentage of the full model window, not context_window.used_percentage: with auto-compact
  # on, that one is measured against the compact threshold (164k of 1M showed as 41%).
  | ( if $used != null and $size != null and $size > 0 then ($used * 100 / $size | floor)
      else (.context_window.used_percentage | pct) end ) as $ctx
  | (.rate_limits.five_hour.used_percentage | pct) as $h5
  | (.rate_limits.seven_day.used_percentage | pct) as $d7
  # agy: one entry per quota bucket, used % = 1 - remaining_fraction (a missing fraction means
  # the bucket is exhausted: Go drops the zero value with omitempty).
  | ( if $agy and (.quota | type) == "object" then
        [ .quota | to_entries[]
          | ((1 - (.value.remaining_fraction // 0)) * 100 | floor) as $p
          | colour($p) + "\(.key | bucket_label) \($p)%"
            + (if $p >= 60 and .value.reset_in_seconds != null
               then reset_in(now + .value.reset_in_seconds) else "" end)
            + "\u001b[0m" ]
      else [] end ) as $quota
  | (env.TACHI_LOAD_WARNING // "") as $load
  | [
      ( if $code == null then empty else "\u001b[1;35m\($code)\u001b[0m" end ),
      ( if $load == "" then empty else "\u001b[31m\($load)\u001b[0m" end ),
      ( if $model == null then empty
        else "\u001b[36m\($model)" + (if $effort == null then "" else "(\($effort))" end) + "\u001b[0m" end ),
      ( colour($ctx) + "ctx "
        + (if $ctx == null then "--" else "\($ctx)%" end)
        + (if $used != null and $size != null then " (\($used | human)/\($size | human))" else "" end)
        + "\u001b[0m" ),
      ( if $h5 == null then empty
        else colour($h5) + "5h \($h5)%"
             + (if $h5 >= 60 then reset_in(.rate_limits.five_hour.resets_at) else "" end)
             + "\u001b[0m" end ),
      ( if $d7 == null then empty
        else colour($d7) + "7d \($d7)%" + "\u001b[0m" end ),
      $quota[]
    ]
  | join(" · ")
' 2>/dev/null || printf 'ctx --'
