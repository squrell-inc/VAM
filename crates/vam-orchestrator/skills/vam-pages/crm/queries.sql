-- name: people :page 25
select id, name, company from person where instr(lower(name || ' ' || company), lower(:q)) > 0 order by name, id;

-- name: person :one
select id, name, company from person where id = :id;

-- name: talks :many
select at, what from talk where person = :id order by id desc;

-- name: deals_of :many
select id, title, value, stage from deal where person = :id order by id;

-- name: stages :many
select stage, count(*) as n from deal group by stage order by stage;

-- name: deals :many
select id, title, value, stage from deal where :stage = '' or stage = :stage order by value desc, id;

-- name: deal :one
select d.id, d.person, d.title, d.value, d.stage, p.name from deal d join person p on p.id = d.person where d.id = :id;
