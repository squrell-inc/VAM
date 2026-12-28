// `:read` works out data for a screen: the screen says data.outlook, and the core runs this.

// name: outlook () :read
function outlook() {
  const chance = { Lead: 0.2, Offer: 0.5 };
  const open = app.all("select stage, sum(value) as value from deal where stage in ('Lead', 'Offer') group by stage");
  const rows = open.map(({ stage, value }) => {
    const likely = Math.round(value * chance[stage]);
    return { stage, likely, rest: value - likely };
  });
  return { rows, text: `About ${euro(sum(rows, "likely"))} of ${euro(sum(open, "value"))}, if one lead in five and every second offer is won` };
}

// name: busy () :read
function busy() {
  const days = app.all(`with recursive d(at) as (select date('now', 'weekday 0', '-181 days') union all select date(at, '+1 day') from d where at < date('now', 'weekday 0'))
    select d.at, (select count(*) from talk where talk.at = d.at) as n from d`);
  const all = days.map((d) => d.n).sort((a, b) => a - b);
  const level = (n) => (n ? 1 + Math.floor((all.indexOf(n) / all.length) * 4) : 0);
  const weeks = [];
  days.forEach((d, i) => {
    if (i % 7 === 0) weeks.push([]);
    weeks.at(-1).push({ ...d, level: level(d.n) });
  });
  return weeks;
}
