// name: add_person (name: text, company: text) :free "{name} added"
// Adds a person and opens them
function add_person({ name, company }) {
  if (app.one('select 1 from person where name = :name and company = :company', { name, company })) app.stop('Already here.');
  const id = app.run('insert into person (name, company) values (:name, :company)', { name, company });
  app.go('person', { id });
}
