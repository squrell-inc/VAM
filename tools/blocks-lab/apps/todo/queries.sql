-- name: todos :many
select * from todo order by status desc, id
-- name: count :one
select count(*) as open from todo where status = 'open'
