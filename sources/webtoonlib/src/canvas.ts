async (src, bubbles) => {
    const image = new Image();
    image.src = src;
    await image.decode();
    const canvas = document.querySelector("canvas");
    const width = canvas.width = image.naturalWidth;
    const height = canvas.height = image.naturalHeight;
    const ctx = canvas.getContext("2d");
    ctx.drawImage(image, 0, 0);
    const scale = width / 800;
    const fitSteps = [1, 0.95, 0.9, 0.85, 0.8, 0.75, 0.7, 0.65, 0.6];

    function wrap(text, limit) {
        const lines = [];
        for (const paragraph of text.split(/\r?\n/)) {
            let line = "";
            for (const word of paragraph.trim().split(/\s+/)) {
                const next = line ? line + " " + word : word;
                if (ctx.measureText(next).width <= limit) {
                    line = next;
                    continue;
                }
                if (line) lines.push(line);
                line = "";
                for (const char of word) {
                    if (line && ctx.measureText(line + char).width > limit) {
                        lines.push(line);
                        line = "";
                    }
                    line += char;
                }
            }
            lines.push(line);
        }
        return lines;
    }

    function color(value) {
        if (/^#[\da-f]{8}$/i.test(value)) return "#" + value.slice(3) + value.slice(1, 3);
        return value ?? "black";
    }

    for (const b of bubbles) {
        const w = Math.trunc(b.width / 100 * width);
        const h = b.height / 100 * height;
        const base = b.fontSize ?? 16;
        const maxSize = Math.max(8, Math.min(base * scale, 2 * base));
        ctx.save();
        ctx.translate(b.x / 100 * width + w / 2, b.y / 100 * height + h / 2);
        ctx.rotate((b.rotation ?? 0) * Math.PI / 180);
        let lines, spacing;
        for (const step of fitSteps) {
            const size = Math.max(10, maxSize * step);
            ctx.font = (b.italic ? "italic " : "") + (b.bold ? "bold " : "") + size + "px sans-serif";
            ctx.letterSpacing = (b.letterSpacing ?? 0) / 100 * size + "px";
            lines = wrap(b.text, w);
            spacing = size * (b.lineHeight ?? 1.2);
            if (lines.length * spacing <= h) break;
        }
        const align = b.textAlign === "left" || b.textAlign === "right" ? b.textAlign : "center";
        ctx.textAlign = align;
        ctx.textBaseline = "middle";
        const x = align === "left" ? -w / 2 : align === "right" ? w / 2 : 0;
        const y = (i) => (i - (lines.length - 1) / 2) * spacing;
        if (b.strokeWidth > 0) {
            ctx.lineWidth = 2 * Math.max(1, b.strokeWidth * scale);
            ctx.strokeStyle = color(b.strokeColor);
            lines.forEach((line, i) => ctx.strokeText(line, x, y(i)));
        }
        ctx.fillStyle = color(b.color);
        lines.forEach((line, i) => ctx.fillText(line, x, y(i)));
        ctx.restore();
    }
    return canvas.toDataURL("image/jpeg", 0.9);
}
