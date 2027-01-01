# Own blocks, HTML parts and tool buttons (vam-pages)

## Own blocks

`MemberCard(p) = Card(...)` makes a block with 0 to 8 parameters, used like a piece in every file of
the app, also in one without screens. It may stand in `app.blocks`, a screen or `parts/<name>.blocks`,
which holds only own blocks. The name starts with a capital and is no piece's. A parameter isn't
`data`, `item` or `here`, and can't be the name of an action or a screen: write those out in the block.

`apps/club/parts/member.blocks`
```
MemberCard(p) = Card([Text(p.name), Badge(p.stage)])
```

## HTML parts

For a drawing that the pieces can't make. `parts/<name>.html` starts with `<!-- Name(a, b) -->`; the
rest is HTML with holes: `{{ ... }}`, `{% for %}`, `{% if %}`, `{% set x = ... %}`. Use it as
`StageBar(data.summary, "Stages")`. VAM writes every value as text.

- Holes stand in text and in quoted attribute values, not in `name`, `type`, `href`, `src` or `on...`.
  In `class` a hole follows a fixed start such as `stage-`.
- Refused: `<script>`, `<style>`, `<link>`, links, pictures, `id`, own colours. `style` takes only
  size, space, grid and flex.
- A `<form>` or button with `data-vam-action="..."` runs an action or move; a form's field names are
  its values. An `:ask` action is asked first.

`apps/club/parts/stage_bar.html`
```
<!-- StageBar(stages, title) -->
<h3>{{ title }}</h3>
<ul>{% for s in stages %}<li class="stage-{{ s.stage }}">{{ s.stage }}: {{ s.people }}</li>{% endfor %}</ul>
```

`apps/club/parts/leave.html`
```
<!-- Leave(id) -->
<form data-vam-action="set_stage">
<input type="hidden" name="id" value="{{ id }}">
<input type="hidden" name="stage" value="Left">
<button type="submit">Mark as left</button>
</form>
```

## Tool buttons (`tools.json`)

A button that calls a tool of a connection or broker. Each entry has `label`, `tool` as
`{connection, name}` or `{broker, name}`, `args`, and `values` (types `string`, `number`, `integer`,
`boolean`, `date`). A `"{title}"` slot in `args` is the whole string and names an entry in `values`.

`apps/club/tools.json`
```
{ "file_issue": {
  "label": "File a Linear issue",
  "tool": { "connection": "linear", "name": "save_issue" },
  "args": { "team": "ENG", "title": "{title}" },
  "values": { "title": { "type": "string", "required": true, "maxLength": 200 } }
} }
```

Use it like an action: `Button("File issue", "file_issue", values: {title: item.name})`.

- A name is not also an action's, not `back`, and doesn't start with `go_`.
- The owner confirms every press. It changes no data of the app. `use_app` and `try_app` never press
  it.
- Exact names: `host_exec.adapter_id` of the tool in `/mnt/drive9/skills/mcp-<connection>/manifest.json`
  is `mcp:<connection>:<name>`; for a broker it is `hosted:<broker>:<name>` in
  `/mnt/drive9/skills/hosted-<broker>/manifest.json`. The name you call isn't always exact. If it is
  not there, make no button.
