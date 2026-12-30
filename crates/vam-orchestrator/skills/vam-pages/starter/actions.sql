-- name: add (title: text, due: date = null) :free "Added {title}"
-- Adds one to-do
insert into todo (title, due) values (:title, :due);

-- name: done (id: integer) :free "Done"
-- Marks a to-do as done
update todo set done = 1 where id = :id;

-- name: remove (id: integer) :ask "Removed"
-- Deletes a to-do
delete from todo where id = :id;
