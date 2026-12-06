// Synthetic mail for the email-list and one-email recipes: invented senders,
// subjects and bodies only (the repository is public). Each case is the data
// model the recipe takes, as the runner fills it.
const SENDERS = [
    "Avery Lane",
    "Book club",
    "Harbor Bikes",
    "Jordan Pike",
    "Neighborhood news",
    "Rowan Ellis",
    "Tidewater Library",
    "Quinn Marsh",
];
const SUBJECTS = [
    "Saturday ride route",
    "Your hold is ready",
    "Minutes from Tuesday",
    "Photos from the picnic",
    "Invoice for the repair",
    "Next month's book",
    "Field trip forms",
    "Weekend weather",
];
const at = (i) =>
    `${1 + (i % 12)}:${String((i * 7) % 60).padStart(2, "0")} ${i % 2 ? "PM" : "AM"}`;
const mail = (i) => ({
    from: SENDERS[i % SENDERS.length],
    time: at(i),
    subject: `${SUBJECTS[i % SUBJECTS.length]} (${i + 1})`,
});

export const list = {
    none: { title: "Inbox", summary: "No new email", unread: [], read: [] },
    one: {
        title: "Inbox",
        summary: "1 unread",
        unread: [
            {
                from: "Avery Lane",
                time: "9:41 AM",
                subject: "Lunch on Friday?",
            },
        ],
        read: [],
    },
    // Long, CJK and right-to-left text, unread mixed with read.
    mixed: {
        title: "Inbox",
        summary: "2 unread",
        unread: [
            {
                from: "Harbor Bikes",
                time: "9:41 AM",
                subject:
                    "Your repair is finished and the bike is ready to collect from the workshop any day this week before six",
            },
            {
                from: "The Tidewater Neighborhood Association Newsletter Committee",
                time: "8:15 AM",
                subject: "Spring cleanup",
            },
        ],
        read: [
            {
                from: "山田 花子",
                time: "Yesterday",
                subject: "週末の予定について",
            },
            {
                from: "Rowan Ellis",
                time: "Mon",
                subject: "مرحبا، هل نلتقي غدا في المكتبة؟",
            },
        ],
    },
    fifty: {
        title: "Inbox",
        summary: "12 unread of 50",
        unread: Array.from({ length: 12 }, (_, i) => mail(i)),
        read: Array.from({ length: 38 }, (_, i) => mail(i + 12)),
    },
};

const PARAGRAPH =
    "The workshop replaced the rear brake cable and trued both wheels. The chain " +
    "was worn past its limit, so it has a new one, and the gears were tuned to match.";
export const email = {
    short: {
        subject: "Lunch on Friday?",
        from: "Avery Lane",
        time: "9:41 AM",
        paragraphs: [
            {
                text: "Are you free for lunch on Friday? The new place by the harbor opens at noon.",
            },
            { text: "Avery" },
        ],
    },
    // A long plain-text body: the bridge's HTML-to-text output, a paragraph each.
    long: {
        subject:
            "Your repair is finished and the bike is ready to collect from the workshop",
        from: "Harbor Bikes",
        time: "Yesterday",
        paragraphs: Array.from({ length: 12 }, (_, i) => ({
            text: i ? PARAGRAPH : "Hello, your bike is ready.",
        })),
    },
};
