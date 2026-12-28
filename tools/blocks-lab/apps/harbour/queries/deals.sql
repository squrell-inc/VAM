-- name: deals :page 24
select id, title, value, stage from deal where stage = :stage order by value desc, id

-- name: deal :one
select d.*, p.name from deal d join person p on p.id = d.person where d.id = :id

-- name: stages :many
select stage, count(*) as n, sum(value) as value from deal group by stage
order by case stage when 'Lead' then 1 when 'Offer' then 2 when 'Won' then 3 else 4 end

-- name: totals :one
select sum(case when stage = 'Won' then value end) as won, sum(case when stage in ('Lead','Offer') then value end) as open,
  (select count(*) from person) as people from deal

-- name: won_by_month :many
select substr(closed, 1, 7) as month, sum(value) as won from deal
where stage = 'Won' and closed >= date('now', 'start of month', '-' || (:months - 1) || ' months') group by month order by month
