// Synthetic days for the agenda recipe, as the runner fills its data model.
const EVENTS = [
    ["8:00 AM", "Swim", "45 min · Pool"],
    ["9:00 AM", "Team sync", "30 min · Room 2"],
    ["10:30 AM", "Dentist", "1 hr · Harbor Clinic"],
    ["12:00 PM", "Lunch with Avery", "1 hr · Harbor Cafe"],
    ["2:00 PM", "Design review", "1 hr · Video call"],
    ["3:30 PM", "Pick up the bike", "15 min · Harbor Bikes"],
    ["5:00 PM", "Book club", "1 hr 30 min · Tidewater Library"],
    ["7:30 PM", "Call home", "30 min"],
];
const event = ([time, title, detail]) => ({ time, title, detail });
export const agenda = {
    empty: {
        title: "Saturday 5 December",
        summary: "Nothing planned",
        events: [],
    },
    eight: {
        title: "Thursday 3 December",
        summary: "8 events",
        events: EVENTS.map(event),
    },
    overlap: {
        title: "Friday 4 December",
        summary: "2 events",
        events: [
            event(["10:00 AM", "Planning workshop", "2 hr · Room 4"]),
            event([
                "11:00 AM",
                "Quarterly review with the regional partners",
                "1 hr · overlaps Planning workshop",
            ]),
        ],
    },
};
