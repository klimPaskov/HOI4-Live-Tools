"""The campaign reviewer (ARCHITECTURE-AUDIT design B, layer L3): one strong model woken only by events,
writing versioned, gated plan patches of rows by id, rolled back when the result it promised does not appear.

    triggers.py  which feed rows wake it (operation_failing, a missed checkpoint whose else is revise,
                 goal_at_risk, war_started / war_ended, revision_requested), one periodic review in a long war,
                 the budget per game year (the plan's, else computed from it), subjects that merge repeats
    packet.py    the compact packet built by code (hard size cap)
    rows.py      the patch format: rows of the declared lists (by id or key) changed, added or removed, keys of the
                 declared sections set; its inverse
    gates.py     shape, ids stable, validate / lint (FAIR rules) / preflight ratchets, checks at landing
    model.py     the model through the strategist launcher on the subscription (no API key in its environment),
                 and the fake reviewer for tests and replays
    core.py      the reviewer: events in, one review at a time in the background, gate, CAS apply as a new plan
                 version, the watch that rolls a patch back and writes the lesson
"""
