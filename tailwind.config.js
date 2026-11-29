/** @type {import('tailwindcss').Config} */
module.exports = {
  content: [
    "./templates/**/*.html",
    "./static/js/**/*.js",
  ],
  safelist: [
    {
      pattern: /^(sm:|md:|lg:)?grid-cols-[1-6]$/,
    },
    {
      pattern: /^(bg|text|border)-(indigo|emerald|amber|rose|slate|sky|purple|pink)-(50|100|200|300|500|600|700|800)$/,
    },
  ],
  theme: {
    extend: {
      fontSize: {
        "2xs": ["0.625rem", { lineHeight: "0.875rem" }],
      },
      boxShadow: {
        "2xs": "0 1px 1px 0 rgb(0 0 0 / 0.03)",
        xs: "0 1px 2px 0 rgb(0 0 0 / 0.05)",
      },
    },
  },
  plugins: [],
};
