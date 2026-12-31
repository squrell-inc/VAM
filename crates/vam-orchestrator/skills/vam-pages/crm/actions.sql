-- name: add_deal (contact: integer, title: text, value: number) :free "Deal added"
-- A new lead for a person
insert into deal (person, title, value, stage) values (:contact, :title, :value, 'Lead');

-- name: add_note (contact: integer, what: text) :free "Note saved"
-- A talk or note, dated today
insert into talk (person, at, what) values (:contact, date('now'), :what);

-- name: offer_deal (id: integer) :free "Moved to Offer"
-- Moves a lead to Offer
insert into talk (person, at, what) select person, date('now'), title || ' moved to Offer' from deal where id = :id and stage = 'Lead';
update deal set stage = 'Offer' where id = :id and stage = 'Lead';

-- name: win_deal (id: integer) :ask "Deal won"
-- Closes an offer as won, for good
update deal set stage = 'Won' where id = :id and stage = 'Offer';

-- name: lose_deal (id: integer) :ask "Deal lost"
-- Closes an open deal as lost, for good
update deal set stage = 'Lost' where id = :id and stage in ('Lead', 'Offer');
