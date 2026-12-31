// Runs in front of every document's own scripts. Tells Katik what the page is still up to, and answers questions about
// the browser like the identity that makes its requests.
((unguessableGlobal, navigatorProperties) => {
  const { apply } = Reflect;
  const setTimeout = window.setTimeout.bind(window);
  // A proxy looks like the function behind it, except in text.
  const behind = new WeakMap();
  const cover = (original, instead) => {
    const proxy = new Proxy(original, instead);
    behind.set(proxy, original);
    return proxy;
  };
  const replace = (object, key, apply) => {
    object[key] = cover(object[key], { apply });
  };
  replace(Function.prototype, "toString", (original, self, args) => apply(original, behind.get(self) || self, args));

  // News is a change to a page's text or elements, or an answer from the network. A timer that has run since the last
  // news without causing any is only waiting for something that nothing else is going to bring. But some pages take
  // several timers to get going, so each gets another second after news and after the first run of a timer.
  let changes = 0;
  let news = 0;
  let lately = 0;
  let answers = 0;
  const progress = () => {
    news++;
    lately = performance.now();
  };
  // A new attribute can show what was hidden. But animations set them all the time, so they count as one change after
  // each piece of news and whenever the number of timers to wait for has changed.
  let restyled = false;
  let countedFor = "";
  const observer = new MutationObserver(note);
  function note(records) {
    if (records.some(record => record.type !== "attributes")) {
      changes++;
      progress();
    } else if (records.length) {
      restyled = true;
    }
  }
  const observe = root => observer.observe(root, { attributes: true, childList: true, characterData: true, subtree: true });
  let observed = false;

  const shadows = new WeakMap();
  replace(Element.prototype, "attachShadow", (original, host, args) => {
    const shadow = apply(original, host, args);
    shadows.set(host, shadow);
    observe(shadow);
    return shadow;
  });

  // The browser runs an idle callback only at its deadline. Chrome runs it once the page is idle.
  replace(window, "requestIdleCallback", (original, self, [callback]) => apply(original, self, [callback, { timeout: 1 }]));

  const timers = new Map();
  let running = null;
  const passOn = newsSeen => {
    const task = (running = { newsSeen });
    setTimeout(() => {
      if (running === task) running = null;
    });
  };
  const watch = (set, clear, delay, repeats) => {
    replace(window, set, (original, self, args) => {
      const [callback, ...rest] = args;
      if (typeof callback !== "function") return apply(original, self, args);
      const wait = delay(rest[0]);
      const timer = { due: performance.now() + wait, newsSeen: running ? running.newsSeen : -1 };
      const id = apply(original, self, [
        function (...values) {
          if (repeats) timer.due = performance.now() + wait;
          else timers.delete(id);
          if (timer.newsSeen < 0) lately = performance.now();
          timer.newsSeen = news;
          passOn(news);
          return apply(callback, this, values);
        },
        ...rest,
      ]);
      timers.set(id, timer);
      return id;
    });
    replace(window, clear, (original, self, args) => {
      timers.delete(args[0]);
      return apply(original, self, args);
    });
  };
  const given = delay => Math.max(0, +delay || 0);
  watch("setTimeout", "clearTimeout", given, false);
  watch("setInterval", "clearInterval", given, true);
  watch("requestAnimationFrame", "cancelAnimationFrame", () => 0, false);
  watch("requestIdleCallback", "cancelIdleCallback", () => 0, false);

  const silent = new Set();
  const follow = (kind, answers) => {
    window[kind] = cover(window[kind], {
      construct(original, args, target) {
        const other = Reflect.construct(original, args, target);
        const newsSeen = running ? running.newsSeen : -1;
        silent.add(other);
        for (const answer of answers) {
          other.addEventListener(answer, () => {
            silent.delete(other);
            // Connections always fail, and pages that dial again never stop.
            if (kind === "WebSocket") passOn(newsSeen);
            else progress();
          });
        }
        return other;
      },
    });
  };
  follow("Worker", ["message", "error"]);
  follow("WebSocket", ["error", "close"]);
  replace(Worker.prototype, "postMessage", (original, worker, args) => {
    silent.add(worker);
    return apply(original, worker, args);
  });
  replace(Worker.prototype, "terminate", (original, worker, args) => {
    silent.delete(worker);
    return apply(original, worker, args);
  });

  // The browser plays nothing but says it does, so some players move on to their next video. Chrome refuses until the
  // visitor clicks.
  replace(HTMLMediaElement.prototype, "play", async () => {
    const why = "play() failed because the user didn't interact with the document first. https://goo.gl/xX8pDD";
    throw new DOMException(why, "NotAllowedError");
  });

  // The browser follows such an element only if it's due at once.
  const followRefresh = () => {
    const refresh = document.querySelector("meta[http-equiv=refresh i]");
    const [, seconds, address] = /^\s*([\d.]+)\s*;\s*(?:url\s*=)?\s*["']?([^"']+)/i.exec(refresh?.content) || [];
    if (seconds > 0 && seconds < 10) window.setTimeout(() => location.replace(address), seconds * 1000);
  };

  // Lets the browser do something else first. Unlike a timer, this is never held back.
  const { port1, port2 } = new MessageChannel();
  const turns = [];
  port1.onmessage = () => turns.shift()();
  const turn = () =>
    new Promise(resolve => {
      turns.push(resolve);
      port2.postMessage(0);
    });

  // Resolves once the page has nothing to do at once. `total` counts the answers it has received so far, and `good`
  // says whether Katik accepts what the page showed last. The browser hands over an answer one turn after the last
  // command, and what the page does with it can take another.
  const look = async (total, good) => {
    for (let quick = 0; quick < 3; ) {
      const start = performance.now();
      await turn();
      quick = performance.now() - start < 2 ? quick + 1 : 0;
    }
    // Observing a long document while it's being parsed takes longer than the parsing itself.
    if (!observed || total !== answers) {
      answers = total;
      progress();
    }
    if (!observed) {
      observe(document);
      followRefresh();
    }
    observed = true;
    note(observer.takeRecords());
    const now = performance.now();
    const waits = [...timers.values()]
      .filter(timer => timer.newsSeen !== news || (!good && timer.due < lately + 1000))
      .map(timer => Math.max(0, Math.ceil(timer.due - now)));
    if (silent.size) waits.push(100);
    const situation = `${lately} ${waits.length}`;
    if (restyled && countedFor !== situation) {
      changes++;
      restyled = false;
      countedFor = situation;
    }
    return { changes, waits };
  };

  const shadow = host => host.shadowRoot || shadows.get(host);
  const roots = root => [root, ...[...root.querySelectorAll("*")].map(shadow).filter(Boolean).flatMap(roots)];
  const inert = document.implementation.createHTMLDocument("");
  const escape = text => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const read = () => {
    const writtenByHand = new Set();
    const mark = node => {
      for (; node && !writtenByHand.has(node); node = node.parentNode || node.host) writtenByHand.add(node);
    };
    for (const root of roots(document)) {
      if (root.host) mark(root.host);
      root.querySelectorAll(root.host ? "noscript, slot" : "noscript").forEach(mark);
    }
    const write = node => {
      if (node.nodeType === Node.TEXT_NODE) return escape(node.data);
      if (node.nodeType !== Node.ELEMENT_NODE) return "";
      if (!writtenByHand.has(node)) return node.outerHTML;
      if (node.localName === "noscript") return "";
      let children = (shadow(node) || node).childNodes;
      if (node.localName === "slot") {
        const assigned = node.assignedNodes();
        return [...(assigned.length ? assigned : children)].map(write).join("");
      }
      const tag = inert.importNode(node, false).outerHTML;
      const end = tag.lastIndexOf("</");
      return tag.slice(0, end) + [...children].map(write).join("") + tag.slice(end);
    };
    const root = document.documentElement;
    return { html: root ? "<!DOCTYPE html>" + write(root) : "", address: location.href };
  };

  // Where to press to accept the cookies or terms that stand in front of a page. A button's name and the closest text
  // around it say what it accepts, which can also be an invitation. A link with such a name can lead to the terms.
  const accept = () => {
    const kinds = "button, [role=button], input[type=button], input[type=submit]";
    const yes = /\b(accept|agree|allow|akzept|zustimm|akkoord|d.accord|accett|acept|aceit|akcept|souhlas)/i;
    const no = /\b(not|don.t|without|nicht|ohne|niet|zonder|pas|sans|non(?!-)|senza|no|sin|n.o|sem|nie|bez)\b/i;
    const words = node => {
      if (node.nodeType === Node.TEXT_NODE) return node.data.trim();
      return node.matches?.(`${kinds}, a, script, style`) ? "" : [...node.childNodes].map(words).join(" ").trim();
    };
    const around = node => node && (words(node) || around(node.parentNode || node.host));
    const accepts = ({ textContent, value, parentNode }) => {
      const name = textContent.trim() || value;
      const topic = `${name} ${around(parentNode)}`;
      return yes.test(name) && !no.test(name) && /cookie|consent|privacy|terms|conditions/i.test(topic);
    };
    const buttons = roots(document).flatMap(root => [...root.querySelectorAll(kinds)]).filter(accepts);
    // What isn't displayed has no size.
    const place = buttons.map(button => button.getBoundingClientRect()).find(({ width, height }) => width && height);
    return place && { x: place.x + place.width / 2, y: place.y + place.height / 2 };
  };
  Object.defineProperty(window, unguessableGlobal, { value: { look, read, accept } });

  const tell = (object, key, value) => {
    const { get, ...rest } = Object.getOwnPropertyDescriptor(object, key);
    Object.defineProperty(object, key, { ...rest, get: cover(get, { apply: () => value }) });
  };
  const { brands, versions, ...plain } = navigatorProperties;
  for (const key in plain) tell(Navigator.prototype, key, plain[key]);
  if (!brands) return tell(Navigator.prototype, "userAgentData", undefined);
  const data = Object.getPrototypeOf(navigator.userAgentData);
  const known = { brands, fullVersionList: versions, uaFullVersion: versions[0].version };
  const correct = values => {
    for (const key in values) if (key in known) values[key] = known[key];
    return values;
  };
  tell(data, "brands", brands);
  replace(data, "toJSON", (original, self, args) => correct(apply(original, self, args)));
  // The browser tells all it knows. Chrome tells what the page asks for.
  replace(data, "getHighEntropyValues", async (original, self, args) => {
    const wanted = new Set(["brands", "mobile", "platform", ...args[0]]);
    const told = Object.entries(correct(await apply(original, self, args)));
    return Object.fromEntries(told.filter(([key]) => wanted.has(key)));
  });
})
