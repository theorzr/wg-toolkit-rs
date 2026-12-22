// The servers' editor: the servers as its model lists them, `servers`, each with its
// `shortName` (its address if empty), `name` (its short name if empty), `address` and
// `key`; the one picked is changed or removed, by its index, `onSave` and `onRemove`.
// After them, the list has two entries of its own: a new server, which the form makes,
// and the quick import. Nothing is picked at first, and clicking the entry picked again
// unpicks it, as saving, with its button or Enter, and removing do. The empty fields show
// what they default to.
//
// The quick import adds the servers an HTTPS link publishes, `onAddLink`, the model's
// `status` saying what it gave, and `fetching` whether it is still being fetched; the
// link is emptied once it added servers.
//
// The client tells this page of no change to its model, which the game's own pages are
// told of: the page draws its list again where the model changes, after its commands and
// as it shows, its view filling the model as it is shown.

// The page's errors, in the client's log, see the view's `onLog`.
window.addEventListener('error', (event) => {
    if (window.model) {
        window.model.onLog({ message: `${event.message} (${event.filename}:${event.lineno})` });
    }
});

// How many frames after a command the page looks for its result, in the model.
const FOLLOW_FRAMES = 60;
// How many frames after a link is added the page looks for its result, a fetch taking up
// to the mod's 10 s: about 30 s.
const LINK_FOLLOW_FRAMES = 1800;
// How many frames after sizing its window the page measures the editor again, and how
// many times at most it sizes it again. Our choice.
const FIT_FRAMES = 30;
const FIT_TRIES = 5;

// What the list's own entries are picked as, servers being picked by their index.
const NEW_SERVER = -1;
const QUICK_IMPORT = -2;

// The server picked, by its index, else `NEW_SERVER` or `QUICK_IMPORT`, none if nothing
// is.
let selected = null;
// The frame the editor is to be measured in, or its window's size looked at, none if
// neither is.
let frame = 0;
// The frame the model is to be looked at in, none if it isn't.
let following = 0;
// The servers and status the editor shows, as text.
let drawn = '';

// Size its window to the editor, two frames later, as the game's own pages do: the client
// ignores a size given before the page is laid out, then gives up after 3 s at a default
// size.
function resize() {
    window.cancelAnimationFrame(frame);
    frame = window.requestAnimationFrame(() => {
        frame = window.requestAnimationFrame(() => fit(FIT_TRIES));
    });
}

// Size the window to the editor, then measure it again each frame for `FIT_FRAMES`
// frames, sizing it again as it changes, `tries` times at most: the client may lay out a
// change only frames later, so that the editor first measures as it was before.
function fit(tries) {
    const editor = field('editor');
    const width = editor.offsetWidth;
    const height = editor.offsetHeight;
    viewEnv.resizeViewPx(width, height);
    let frames = FIT_FRAMES;
    function look() {
        const measured = editor.offsetWidth === width && editor.offsetHeight === height;
        if (!measured && tries > 0) {
            fit(tries - 1);
        } else if (--frames > 0) {
            frame = window.requestAnimationFrame(look);
        } else {
            frame = 0;
        }
    }
    frame = window.requestAnimationFrame(look);
}

function field(id) {
    return document.getElementById(id);
}

// The servers of the model, as plain objects.
function servers() {
    const list = window.model.servers;
    const result = [];
    for (let i = 0; i < list.length; i++) {
        const server = list[i].value;
        result.push({
            shortName: server.shortName,
            name: server.name,
            address: server.address,
            key: server.key,
        });
    }
    return result;
}

// Pick an entry of the list clicked, or unpick it if it was.
function toggle(index) {
    pick(index === selected ? null : index);
}

// Pick an entry of the list, none for nothing: the quick import shows the link, a server
// fills the form, and a new server empties it.
function pick(index) {
    const list = servers();
    if (index === QUICK_IMPORT || index === NEW_SERVER) {
        selected = index;
    } else {
        selected = index !== null && index >= 0 && index < list.length ? index : null;
    }
    field('import').style.display = selected === QUICK_IMPORT ? 'block' : 'none';
    field('form').style.display = selected === NEW_SERVER || serverPicked() ? 'block' : 'none';
    const server = serverPicked() ? list[selected] : { shortName: '', name: '', address: '', key: '' };
    field('shortName').value = server.shortName;
    field('name').value = server.name;
    field('address').value = server.address;
    // On one line, its line breaks spaces: the mod rebuilds its lines as it saves it.
    field('key').value = server.key.replace(/\s+/g, ' ').trim();
    field('remove').style.visibility = serverPicked() ? 'visible' : 'hidden';
    showDefaults();
    render();
}

// Whether a server is picked, rather than an entry of the list's own, or nothing.
function serverPicked() {
    return selected !== null && selected >= 0;
}

// Show what the empty names default to, as their placeholders: the short name the
// address, and the name the short name.
function showDefaults() {
    const address = field('address').value.trim();
    const shortName = field('shortName').value.trim() || address;
    field('shortName').placeholder = address || 'the address';
    field('name').placeholder = shortName || 'the short name';
}

// Save the form's server, a new one if a new server is picked, then unpick it, so that
// the list shows the server saved.
function save() {
    const address = field('address').value.trim();
    if (!address) {
        field('address').focus();
        return;
    }
    window.model.onSave({
        index: selected,
        shortName: field('shortName').value,
        name: field('name').value,
        address: address,
        key: field('key').value,
    });
    follow();
    pick(null);
}

// What the editor shows of the model, as text.
function shown() {
    return JSON.stringify({ servers: servers(), status: window.model.status });
}

// Add the servers published at the link given, see `onAddLink`, then follow its fetch.
function addLink() {
    const url = field('url').value.trim();
    if (!url || window.model.fetching) {
        field('url').focus();
        return;
    }
    const before = JSON.stringify(servers());
    window.model.onAddLink({ url: url });
    follow(LINK_FOLLOW_FRAMES, () => {
        if (JSON.stringify(servers()) !== before) {
            field('url').value = '';
        }
    });
}

// Draw the editor again as the model differs from it, after a command, looked at each
// frame until it changed and isn't fetching a link, for `frames` frames at most; then
// `settled`, if given.
function follow(frames = FOLLOW_FRAMES, settled = null) {
    let changed = false;
    function look() {
        if (shown() !== drawn) {
            changed = true;
            render();
        }
        if ((changed && !window.model.fetching) || --frames <= 0) {
            following = 0;
            if (settled) {
                settled();
            }
        } else {
            following = window.requestAnimationFrame(look);
        }
    }
    window.cancelAnimationFrame(following);
    following = window.requestAnimationFrame(look);
}

function render() {
    const list = field('list');
    list.innerHTML = '';
    const all = servers();
    drawn = shown();
    const status = field('status');
    status.textContent = window.model.status;
    status.style.display = window.model.status ? 'block' : 'none';
    field('addLink').classList.toggle('disabled', window.model.fetching);
    all.forEach((server, index) => {
        const row = entry(index, server.name || server.shortName);
        const address = document.createElement('span');
        address.className = 'address';
        address.textContent = server.address + (server.key ? '' : '  (no key)');
        row.appendChild(address);
        list.appendChild(row);
    });
    list.appendChild(entry(NEW_SERVER, 'New server...'));
    list.appendChild(entry(QUICK_IMPORT, 'Quick import server...'));
    resize();
}

// An entry of the list, picked as `index` when clicked, or unpicked if it was, showing
// `label`.
function entry(index, label) {
    const row = document.createElement('div');
    row.className = index >= 0 ? 'server' : 'server action';
    row.classList.toggle('selected', index === selected);
    const name = document.createElement('span');
    name.textContent = label;
    row.appendChild(name);
    row.addEventListener('click', () => toggle(index));
    return row;
}

// Ready once its DOM is built, see the client's `gui/gameface/js/index.js`, and the
// engine is.
const ready = Promise.all([
    new Promise((resolve) => window.isDomBuilt ? resolve() : engine.on('self.onDomBuilt', resolve)),
    engine.whenReady,
]);

ready.then(() => {

    engine.on('self.onShowingStatusChanged', () => render());

    field('save').addEventListener('click', save);
    field('addLink').addEventListener('click', addLink);
    // Enter in the link adds it.
    field('url').addEventListener('keydown', (event) => {
        if (event.key === 'Enter' || event.keyCode === 13) {
            event.preventDefault();
            addLink();
        }
    });
    // Enter in any of the form's fields saves it.
    field('form').addEventListener('keydown', (event) => {
        if (event.key === 'Enter' || event.keyCode === 13) {
            event.preventDefault();
            save();
        }
    });
    // The names' defaults follow what they default to, as it is typed.
    for (const id of ['shortName', 'address']) {
        field(id).addEventListener('input', showDefaults);
        field(id).addEventListener('keyup', showDefaults);
    }
    field('remove').addEventListener('click', () => {
        if (serverPicked()) {
            window.model.onRemove({ index: selected });
            pick(null);
            follow();
        }
    });
    field('close').addEventListener('click', () => window.model.onClose());

    pick(null);

});
