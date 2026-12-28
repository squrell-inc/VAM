-- name: add (title: text) "Added"
insert into todo(title) values (:title)
-- name: done (id: integer) "Done"
update todo set status = 'done' where id = :id
