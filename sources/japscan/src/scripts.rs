pub(crate) const AD: &str = r"(function(){
    if (window.aclib) return;
    window.aclib = {
        runPop: function runPop(){},
        runBanner: function runBanner(){},
        runNative: function runNative(){},
        runInPagePush: function runInPagePush(){},
        isShowingPop: false,
    };
})();";

pub(crate) const PAGINATED_HOOK: &str = r"(function(){
    if (window.__japscanHooked) return;
    window.__japscanHooked = true;
    var drawn = 0;
    window.__japscanDrawn = new WeakMap();
    window.__japscanCanvases = [];
    var _draw = CanvasRenderingContext2D.prototype.drawImage;
    CanvasRenderingContext2D.prototype.drawImage = function(img){
        try {
            if (img && typeof img.src === 'string' && img.src.indexOf('blob:') === 0) {
                var canvases = window.__japscanCanvases;
                var at = canvases.indexOf(this.canvas);
                if (at >= 0) canvases.splice(at, 1);
                canvases.push(this.canvas);
                if (canvases.length > 8) canvases.shift();
                window.__japscanDrawn.set(this.canvas, { url: img.src, n: ++drawn });
            }
        } catch(e) {}
        return _draw.apply(this, arguments);
    };
    try {
        CanvasRenderingContext2D.prototype.drawImage.toString = function(){
            return 'function drawImage() { [native code] }';
        };
    } catch(e) {}
})();";

pub(crate) const STRIP_HOOK: &str = r"(function(){
    try {
        var nativeLog = console.log.bind(console);
        window.__jlog = function(){ try { nativeLog.apply(console, arguments); } catch(e) {} };
    } catch(e) {
        window.__jlog = function(){};
    }
    window.__jlog('[japscan] onPageStarted JS entered, alreadyHooked=' + (window.__japscanHooked === true) + ' url=' + location.href);
    if (window.__japscanHooked) return;
    window.__japscanHooked = true;

    var masked = new WeakMap();
    var origFnToString = Function.prototype.toString;
    function mask(fn, name){
        try { masked.set(fn, 'function ' + name + '() { [native code] }'); } catch(e) {}
        return fn;
    }
    var patchedToString = function toString(){
        var m = masked.get(this);
        if (m !== undefined) return m;
        return origFnToString.call(this);
    };
    Function.prototype.toString = patchedToString;
    mask(patchedToString, 'toString');

    try {
        var closedRoots = new WeakMap();
        var _attach = Element.prototype.attachShadow;
        var newAttach = function attachShadow(init){
            var requested = (init && init.mode) || 'open';
            var opts = {};
            if (init) { for (var k in init) opts[k] = init[k]; }
            opts.mode = 'open';
            var sr = _attach.call(this, opts);
            if (requested === 'closed') {
                try { closedRoots.set(this, sr); } catch(e) {}
            }
            return sr;
        };
        Element.prototype.attachShadow = newAttach;
        mask(newAttach, 'attachShadow');

        var origDesc = Object.getOwnPropertyDescriptor(Element.prototype, 'shadowRoot');
        var origGetter = origDesc && origDesc.get;
        var newGetter = function get(){
            if (closedRoots.has(this)) return null;
            return origGetter ? origGetter.call(this) : null;
        };
        Object.defineProperty(Element.prototype, 'shadowRoot', {
            get: newGetter,
            configurable: true,
        });
        mask(newGetter, 'get shadowRoot');

        window.__japscanShadowRootFor = function(el){
            try {
                if (closedRoots.has(el)) return closedRoots.get(el);
                return origGetter ? origGetter.call(el) : el.shadowRoot;
            } catch(e) { return null; }
        };
    } catch(e) {
        window.__jlog('[japscan] shadow hook failed: ' + e);
    }

    try {
        var _rAF = window.requestAnimationFrame;
        var newRAF = function requestAnimationFrame(cb){
            return setTimeout(function(){
                try { cb(performance.now()); } catch(e) {}
            }, 16);
        };
        window.requestAnimationFrame = newRAF;
        mask(newRAF, 'requestAnimationFrame');
    } catch(e) {
        window.__jlog('[japscan] rAF hook failed: ' + e);
    }

    try {
        window.__japscanLastDraw = 0;
        var _drawImage = CanvasRenderingContext2D.prototype.drawImage;
        var newDrawImage = function drawImage(){
            try {
                window.__japscanLastDraw = Date.now();
            } catch(e) {}
            return _drawImage.apply(this, arguments);
        };
        CanvasRenderingContext2D.prototype.drawImage = newDrawImage;
        mask(newDrawImage, 'drawImage');
    } catch(e) {
        window.__jlog('[japscan] draw hook failed: ' + e);
    }

    try {
        var defineGetter = function(obj, name, val){
            try {
                Object.defineProperty(obj, name, {
                    get: function(){ return val; },
                    configurable: true,
                });
            } catch(e) { window.__jlog('[japscan] defineGetter ' + name + ' failed: ' + e); }
        };
        defineGetter(window, 'innerWidth', 2560);
        defineGetter(window, 'innerHeight', 1214);
        defineGetter(window, 'devicePixelRatio', 0.75);
        defineGetter(window.screen, 'width', 1920);
        defineGetter(window.screen, 'height', 1080);
        defineGetter(window.screen, 'availWidth', 1920);
        defineGetter(window.screen, 'availHeight', 1040);
        defineGetter(navigator, 'userAgent', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36');
        defineGetter(navigator, 'appVersion', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36'.substring(8));
        defineGetter(navigator, 'platform', 'Win32');
        defineGetter(navigator, 'maxTouchPoints', 0);
        defineGetter(navigator, 'hardwareConcurrency', 12);
        try { delete window.ontouchstart; } catch(e) {}

        var _mm = window.matchMedia.bind(window);
        var newMM = function matchMedia(q){
            var orig = _mm(q);
            var shouldForceTrue = (
                q === '(pointer: fine)' ||
                q === '(hover: hover)' ||
                /\(min-width:\s*\d+px\)/.test(q) ||
                /\(min-device-width:\s*\d+px\)/.test(q)
            );
            if (!shouldForceTrue) return orig;
            return new Proxy(orig, {
                get: function(t, k){
                    if (k === 'matches') return true;
                    var v = t[k];
                    return typeof v === 'function' ? v.bind(t) : v;
                },
            });
        };
        window.matchMedia = newMM;
        mask(newMM, 'matchMedia');
    } catch(e) {
        window.__jlog('[japscan] env spoof failed: ' + e);
    }

    window.__jlog('[japscan] hooks installed');
})();";

pub(crate) const PAGINATED_DRIVER: &str = r#"void (async function(){
    if (window.__japscanDriverStarted) return;
    window.__japscanDriverStarted = true;
    var sleep = function(ms){ return new Promise(function(r){ setTimeout(r, ms); }); };

    async function saveBlobUrl(u){
        if (!u) return false;
        try {
            var r = await fetch(u);
            var b = await r.blob();
            var d = await new Promise(function(res, rej){
                var fr = new FileReader();
                fr.onload = function(){ res(fr.result); };
                fr.onerror = rej;
                fr.readAsDataURL(b);
            });
            if (typeof d === 'string' && d.indexOf('data:image/') === 0) {
                window.__japscanQueue.push(d);
                return true;
            }
        } catch(e) {
            console.log('[japscan] saveBlobUrl failed: ' + e);
        } finally {
            try { URL.revokeObjectURL(u); } catch(e) {}
        }
        return false;
    }

    function shownImage(){
        var last = null;
        var canvases = window.__japscanCanvases;
        for (var i = 0; i < canvases.length; i++) {
            if (!canvases[i].isConnected) continue;
            var d = window.__japscanDrawn.get(canvases[i]);
            if (d && (!last || d.n > last.n)) last = d;
        }
        return last && last.url;
    }

    async function waitForPage(previous){
        for (var w = 0; w < 15000; w += 100) {
            var u = shownImage();
            if (u && u !== previous) return u;
            await sleep(100);
        }
        return null;
    }

    for (var waited = 0; waited < 20000 && !shownImage(); waited += 100) {
        await sleep(100);
    }
    if (document.querySelector('#full-reader div[id^="d-img-"]')) {
        console.log('[japscan] the DOM mounted the long-strip reader, reloading in webtoon mode');
        try { window.__japscanQueue.push("mismatch"); } catch(e) {}
        return;
    }

    var sel = document.getElementById('pages');
    var total = sel ? sel.options.length : 1;
    var nextBtn = document.getElementById('block-right');
    console.log('[japscan] paginated mode, total = ' + total + ', next=' + !!nextBtn);

    function nav(btn, fallbackKey){
        try {
            if (btn) { btn.click(); return; }
            document.dispatchEvent(new KeyboardEvent('keydown', {
                key: fallbackKey, code: fallbackKey,
                which: fallbackKey === 'ArrowRight' ? 39 : 37,
                keyCode: fallbackKey === 'ArrowRight' ? 39 : 37,
                bubbles: true,
            }));
        } catch(e) {
            console.log('[japscan] nav failed: ' + e);
        }
    }

    var saved = 0;
    var shown = null;
    for (var i = 0; i < total; i++) {
        var u = await waitForPage(shown);
        if (i < total - 1) nav(nextBtn, 'ArrowRight');
        if (u) shown = u;
        if (u && await saveBlobUrl(u)) {
            saved++;

        } else {
            console.log('[japscan] page ' + (i + 1) + ' not saved');
            try { window.__japscanQueue.push(''); } catch(e) {}
        }
    }

    console.log('[japscan] done, ' + saved + ' / ' + total + ' pages saved');
    try {
        window.__japscanQueue.push("done");
    } catch(e) {
        console.log('[japscan] passDone failed: ' + e);
    }
})();"#;

pub(crate) const STRIP_DRIVER: &str = r#"void (async function(){
    if (window.__japscanDriverStarted) return;
    window.__japscanDriverStarted = true;
    var sleep = function(ms){ return new Promise(function(r){ setTimeout(r, ms); }); };
    window.__jlog('[japscan] driver start');

    var shadowFor = window.__japscanShadowRootFor || function(){ return null; };
    function gatherCanvases(root, out) {
        if (!root) return;
        if (root.nodeType === 1 && root.tagName === 'CANVAS') {
            out.push(root);
        }
        var sr = null;
        try { sr = shadowFor(root); } catch(e) {}
        if (sr) {
            var sk = sr.children;
            if (sk) {
                for (var i = 0; i < sk.length; i++) gatherCanvases(sk[i], out);
            }
        }
        var ch = root.children;
        if (ch) {
            for (var j = 0; j < ch.length; j++) gatherCanvases(ch[j], out);
        }
    }

    function findTileWrapper(container){
        if (!container) return null;
        for (var ci = 0; ci < container.children.length; ci++) {
            var ch = container.children[ci];
            if (ch.tagName === 'DIV' && ('' + ch.className).indexOf('cc') === 0) {
                return ch;
            }
        }
        return null;
    }

    function discoverTiles(container){
        if (!container) return [];
        var wrap = findTileWrapper(container);
        if (wrap) {
            var direct = [];
            for (var di = 0; di < wrap.children.length; di++) {
                var w = wrap.children[di];
                if (w.tagName === 'CANVAS' && w.width > 0 && w.height > 0) {
                    direct.push(w);
                }
            }
            if (direct.length > 0) {
                var outArr = [];
                for (var di2 = 0; di2 < direct.length; di2++) {
                    outArr.push({ host: direct[di2], canvases: [direct[di2]] });
                }
                return outArr;
            }
        }
        var canvases = [];
        gatherCanvases(container, canvases);
        if (canvases.length === 0) return [];
        var map = new Map();
        var order = [];
        for (var i = 0; i < canvases.length; i++) {
            var c = canvases[i];
            if (c.width <= 0 || c.height <= 0) continue;
            var rn = c.getRootNode && c.getRootNode();
            var host = (rn && rn.host) ? rn.host : container;
            if (!map.has(host)) {
                map.set(host, []);
                order.push(host);
            }
            map.get(host).push(c);
        }
        var out = [];
        for (var k = 0; k < order.length; k++) {
            out.push({ host: order[k], canvases: map.get(order[k]) });
        }
        return out;
    }

    function pickTileCanvas(tile){
        if (tile.host instanceof HTMLCanvasElement) return tile.host;
        try {
            if (tile.host && tile.host.canvas instanceof HTMLCanvasElement) {
                return tile.host.canvas;
            }
        } catch(e) {}
        var arr = tile.canvases || [];
        for (var i = 0; i < arr.length; i++) {
            var s = null;
            try { s = window.getComputedStyle(arr[i]); } catch(e) {}
            if (s && s.position === 'relative') return arr[i];
        }
        return arr[0] || null;
    }

    async function waitForTileReady(tile, timeoutMs){
        var w = 0;
        var quietMs = 600;
        while (w < timeoutMs) {
            var anySized = false;
            try {
                if (tile.host && tile.host.canvas && tile.host.canvas.width > 0) anySized = true;
            } catch(e) {}
            if (!anySized) {
                var arr = tile.canvases || [];
                for (var i = 0; i < arr.length; i++) {
                    if (arr[i].width > 0 && arr[i].height > 0) { anySized = true; break; }
                }
            }
            if (anySized) {
                var hostReady = true;
                try {
                    if (tile.host && ('cw' in tile.host)) {
                        hostReady = !!(tile.host.cw && tile.host.ch);
                    }
                } catch(e) {}
                var sinceDraw = Date.now() - (window.__japscanLastDraw || 0);
                if (hostReady && sinceDraw >= quietMs) return w;
            }
            await sleep(150);
            w += 150;
        }
        return -1;
    }

    function tileToDataUri(tile){
        try {
            var c = pickTileCanvas(tile);
            if (!c || !c.width || !c.height) return null;
            return c.toDataURL('image/jpeg', 0.92);
        } catch(e) { return null; }
    }

    var listedSince = -1;
    for (var waited = 0; waited < 20000; waited += 250) {
        var pageList = document.getElementById('pages');
        var pageCount = pageList ? pageList.options.length : 0;
        var stripPages = document.querySelectorAll('#full-reader div[id^="d-img-"]').length;
        if (pageCount > 0 && stripPages >= pageCount) break;
        if (pageCount > 0 && stripPages === 0) {
            if (listedSince < 0) listedSince = waited;
            else if (waited - listedSince >= 2000) break;
        }
        await sleep(250);
    }

    var fullReader = document.getElementById('full-reader');
    var singleReader = document.querySelector('[id^="single-reader"]');
    var dImgContainers = fullReader
        ? Array.from(fullReader.querySelectorAll('div[id^="d-img-"]'))
              .sort(function(a, b){
                  return parseInt(a.id.replace('d-img-', ''), 10)
                       - parseInt(b.id.replace('d-img-', ''), 10);
              })
        : [];
    var singleHidden = singleReader && singleReader.classList.contains('d-none');
    var isWebtoon = dImgContainers.length > 0 && (singleHidden || !singleReader);
    var urlHint = location.pathname.split('/')[1];
    var hintMode = (urlHint === 'manhwa' || urlHint === 'manhua') ? 'webtoon' : 'paginated';
    var domMode = isWebtoon ? 'webtoon' : 'paginated';
    window.__jlog('[japscan] mode: webtoon=' + isWebtoon + ' pages=' + dImgContainers.length + ' urlHint=' + hintMode + ' dom=' + domMode + (hintMode !== domMode ? ' MISMATCH' : '') + ' after ' + waited + ' ms');



    if (isWebtoon) {
        var total = dImgContainers.length;
        if (singleReader && singleReader.parentNode) {
            try { singleReader.parentNode.removeChild(singleReader); } catch(e) {}
        }
        var tilesEmitted = 0;
        function expectedTileCount(container){
            var wrap = findTileWrapper(container);
            if (!wrap) return 1;
            var n = 0;
            for (var ki = 0; ki < wrap.children.length; ki++) {
                if (wrap.children[ki].tagName === 'CANVAS') n++;
            }
            return n > 0 ? n : 1;
        }
        async function captureOnce(container, pageLabel, savedHosts){
            var saved = 0;
            var tiles = discoverTiles(container);
            for (var ti = 0; ti < tiles.length; ti++) {
                var tile = tiles[ti];
                if (!tile.host || savedHosts.has(tile.host)) continue;
                var ready = await waitForTileReady(tile, 6000);
                if (ready < 0) continue;
                var picked = pickTileCanvas(tile);
                if (!picked || !picked.width || !picked.height) continue;
                var uri = tileToDataUri(tile);
                if (!uri) continue;
                try {
                    window.__japscanQueue.push(uri);
                    savedHosts.add(tile.host);
                    saved++;
                    tilesEmitted++;
                    window.__jlog('[japscan] ' + pageLabel + ' tile #' + savedHosts.size + ' saved (' + picked.width + 'x' + picked.height + ', ' + uri.length + ' chars)');
                } catch(e) {
                    window.__jlog('[japscan] ' + pageLabel + ' savePage failed: ' + e);
                }
            }
            return saved;
        }
        for (var i = 0; i < total; i++) {
            var container = dImgContainers[i];
            var pageLabel = 'd-img-' + i;
            var expected = expectedTileCount(container);
            try { container.scrollIntoView({ block: 'start' }); } catch(e) {}
            await sleep(100);
            var savedHosts = new Set();
            await captureOnce(container, pageLabel, savedHosts);
            if (savedHosts.size < expected) {
                var contRect = container.getBoundingClientRect();
                var baseY = (window.scrollY || 0) + contRect.top;
                var contH = container.offsetHeight || contRect.height || 2100;
                var step = Math.max(400, Math.floor((window.innerHeight || 4096) * 0.5));
                for (var sy = 0; sy <= contH + step && savedHosts.size < expected; sy += step) {
                    window.scrollTo(0, baseY + sy - 100);
                    await sleep(400);
                    await captureOnce(container, pageLabel, savedHosts);
                }
            }
            window.__jlog('[japscan] ' + pageLabel + ' completed: ' + savedHosts.size + '/' + expected + ' tile(s)');
            try {
                if (container.parentNode) container.parentNode.removeChild(container);
            } catch(e) {}
            dImgContainers[i] = null;
        }
        window.__jlog('[japscan] webtoon done, ' + tilesEmitted + ' tile(s) saved across ' + total + ' d-img containers');
        try { window.__japscanQueue.push("done"); } catch(e) {}
        return;
    }

    window.__jlog('[japscan] the DOM mounted the paginated reader, reloading in paginated mode');
    try { window.__japscanQueue.push("mismatch"); } catch(e) {}
})();"#;
