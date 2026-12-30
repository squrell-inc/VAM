-- name: totals :one
select count(*) as open from todo where done = 0;

-- name: todos :many
select id, title, due, case done when 1 then 'done' else 'open' end as status
from todo order by done, due is null, due, id;
