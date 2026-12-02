// Copies the newest proof (devnet preferred) into the dashboard's public folder.
import fs from "node:fs";
const src = fs.existsSync("docs/devnet-proof.json") ? "docs/devnet-proof.json" : "docs/localnet-proof.json";
fs.copyFileSync(src, "app/public/proof.json");
console.log(`app/public/proof.json <- ${src}`);
