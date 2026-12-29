//! Tabler Icons (MIT, v3.52.0) outline glyphs at Matilde's 1.5-point stroke, embedded as SVG
//! so Rune's SVG icon rasterizer keeps every control crisp at any scale.

use rune::Icon;

macro_rules! tabler {
    ($name:ident, $slug:literal, $body:literal) => {
        pub static $name: Icon = Icon::svg(
            $slug,
            concat!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">"##,
                $body,
                "</svg>"
            ),
        );
    };
}

tabler!(
    SEARCH,
    "search",
    r##"<path d="M3 10a7 7 0 1 0 14 0a7 7 0 1 0 -14 0" /><path d="M21 21l-6 -6" />"##
);

tabler!(
    SIDEBAR,
    "layout-sidebar",
    r##"<path d="M4 6a2 2 0 0 1 2 -2h12a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2l0 -12" /><path d="M9 4l0 16" />"##
);

tabler!(
    HOME,
    "home",
    r##"<path d="M5 12l-2 0l9 -9l9 9l-2 0" /><path d="M5 12v7a2 2 0 0 0 2 2h10a2 2 0 0 0 2 -2v-7" /><path d="M9 21v-6a2 2 0 0 1 2 -2h2a2 2 0 0 1 2 2v6" />"##
);

tabler!(
    EDIT,
    "edit",
    r##"<path d="M7 7h-1a2 2 0 0 0 -2 2v9a2 2 0 0 0 2 2h9a2 2 0 0 0 2 -2v-1" /><path d="M20.385 6.585a2.1 2.1 0 0 0 -2.97 -2.97l-8.415 8.385v3h3l8.385 -8.415" /><path d="M16 5l3 3" />"##
);

tabler!(
    SUN_MOON,
    "sun-moon",
    r##"<path d="M9.173 14.83a4 4 0 1 1 5.657 -5.657" /><path d="M11.294 12.707l.174 .247a7.5 7.5 0 0 0 8.845 2.492a9 9 0 0 1 -14.671 2.914" /><path d="M3 12h1" /><path d="M12 3v1" /><path d="M5.6 5.6l.7 .7" /><path d="M3 21l18 -18" />"##
);

tabler!(
    FILE_TEXT,
    "file-text",
    r##"<path d="M14 3v4a1 1 0 0 0 1 1h4" /><path d="M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2" /><path d="M9 9l1 0" /><path d="M9 13l6 0" /><path d="M9 17l6 0" />"##
);
