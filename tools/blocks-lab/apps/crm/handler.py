# Lab handler: takes {"action", "input", "state"} on stdin, prints {"message", "state"}.
import json, sys
r = json.load(sys.stdin); s, i = r["state"], r["input"]
if r["action"] == "add_contact":
    s["contacts"].insert(0, {"id": max([c["id"] for c in s["contacts"]] + [0]) + 1, "name": i["name"], "email": i["email"],
                             "company": i.get("company", ""), "stage": i["stage"]})
elif r["action"] == "mark_won":
    for c in s["contacts"]:
        if c["id"] == int(i["id"]): c["stage"] = "Won"
s["contact_count"] = len(s["contacts"]); s["won_this_month"] = sum(c["stage"] == "Won" for c in s["contacts"])
print(json.dumps({"message": "Saved", "state": s}))
