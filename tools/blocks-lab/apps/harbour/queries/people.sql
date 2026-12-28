-- name: people :page 25
select p.id, p.name, p.company, (select max(at) from talk where person = p.id) as last
from person p where p.name like '%' || :q || '%' or p.company like '%' || :q || '%' order by p.name, p.id

-- name: person :one
select * from person where id = :id

-- name: talks :many
select at, what from talk where person = :id order by at desc, id desc

-- name: deals_of :many
select id, title, value, stage from deal where person = :id order by value desc

-- name: quiet :many
select p.id, p.name, p.company, max(t.at) as last from deal d join person p on p.id = d.person join talk t on t.person = p.id
where d.stage = 'Offer' group by p.id order by last limit 6
