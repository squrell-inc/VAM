// Only what SQL can't say well. `app` is the whole SDK: all, one, run, stop, go.

// name: add_person (name: text, company: text) "{name} added"
function add_person({ name, company }) {
  name = name.trim().replace(/\s+/g, " ");
  if (!name.includes(" ")) app.stop("Write a first and a last name");
  const same = app.one("select id from person where lower(name) = lower(:name) and lower(company) = lower(:company)", { name, company });
  if (same) { app.go("person", { id: same.id }); return `${name} was already here`; }
  const id = app.run("insert into person(name, company, since) values (:name, :company, date('now'))", { name, company });
  app.go("person", { id });
}
