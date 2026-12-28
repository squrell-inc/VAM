-- name: add_note (person: integer, what: text) "Note saved"
insert into talk(person, at, what) values (:person, date('now'), :what)

-- name: move_deal (id: integer, to: text) "Moved to {to}"
update deal set stage = :to, closed = case when :to = 'Won' then date('now') end where id = :id;
insert into talk(person, at, what) select person, date('now'), title || ' moved to ' || :to from deal where id = :id
