-- name: add_deal (person: integer, title: text, value: number) :free "Deal added"
insert into deal (person, title, value, stage) values (:person, :title, :value, 'Lead');

-- name: add_note (person: integer, what: text) :free "Note saved"
insert into talk (person, at, what) values (:person, date('now'), :what);

-- name: move_deal (id: integer, to: text) :free "Moved to {to}"
update deal set stage = :to where id = :id;
insert into talk (person, at, what) select person, date('now'), title || ' moved to ' || :to from deal where id = :id;

-- name: lose_deal (id: integer) :ask "Deal lost"
update deal set stage = 'Lost' where id = :id;
