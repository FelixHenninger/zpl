let zpl_global = { configuration: {} };

function encodeB64(buffer) {
  if (Uint8Array.prototype.toBase64 !== undefined) {
    // Prefer the native version if available.
    return buffer.toBase64();
  }

  // Standard flavor.
  ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'

  const encoded_length = 0|(buffer.length / 3 * 4 + 0.9);
  let o = Array.from('='.repeat(encoded_length));

  for (let i = 0; i < buffer.length; i += 3) {
    const s = buffer.slice(i, i+3);
    const oidx = i / 3 * 4;
    o[oidx+0] = ALPHABET[s[0] >> 2];
    o[oidx+1] = ALPHABET[(s[0] & 0x03) << 4 | (s[1] >> 4)];
    if(s.length > 1) o[oidx+2] = ALPHABET[(s[1] & 0x0f) << 2 | (s[2] >> 6)];
    if(s.length > 2) o[oidx+3] = ALPHABET[(s[2] & 0x3f)];
  }

  return o.join('');
}

function populate_state_from_local_storage() {
  if (stored = localStorage.getItem( 'zpl_global' )) {
    try {
      /* Not doing recursive things for now so assign is fine */
      Object.assign(zpl_global.configuration, JSON.parse(stored));
    } catch(_e) { }
    console.log('Read ', zpl_global.configuration, zpl_global.configuration.looked_at_printer);
  }
}

function reset_from_state() {
  if (lap = zpl_global.configuration.looked_at_printer) {
    if (zpl_global.info?.[lap]) {
      document.getElementById('zpl-api-printer').value = lap;
      onchange_printer(null, zpl_global.info);
    }
  }
}

function populate_local_storage_from_state() {
  console.log('Populate', zpl_global);
  localStorage.setItem( 'zpl_global', JSON.stringify( zpl_global.configuration ));
}

function indicate_printer_as_weak(printer) {
  zpl_global.configuration.looked_at_printer = printer;
  populate_local_storage_from_state();
}

// This is sync, everything on the UI thread is ready when this is called. Just get it from the form.
function make_template_job() {
  function get_input_value(name) {
    const input = document.querySelector(`#json-template-form input[name="${name}"]`);
    if (input) {
      return input.value;
    }
    return '';
  }

  return {
    'JsonTemplate': {
      'template': 'Example',
      'data': {
        'content': get_input_value('content'),
        'details': get_input_value('details'),
        'icon': '',
        'id': get_input_value('id'),
      }
    }
  };
}

async function preview_template() {
  const printer = document.getElementById('zpl-api-printer').value;

  const response = await fetch(`/api/v1/preview/${printer}`, {
    method: 'POST',
    body: JSON.stringify(make_template_job()),
    headers: {
      "Content-Type": "application/json",
    },
  });

  await show_file_info_from_respose(response);
}

async function print_template() {
  const printer = document.getElementById('zpl-api-printer').value;
  const job = make_template_job();
  print_from_job_promise(printer, Promise.resolve(job));
}

async function regenerate_printer_info(info, print_api) {
  if (print_api === undefined) {
    info.innerText = "Select a valid printer";
    return;
  }

  info.innerHTML = '';

  info.appendChild((() => {
    const d = document.createElement(`p`);
    d.innerText = `Name: ${print_api.display_name}`;
    return d;
  })());

  info.appendChild((() => {
    const d = document.createElement(`p`);
    d.innerText = print_api.is_up ? `Status: OK` :  `Status: Down`;

    if (print_api.updated_at_unix) {
      const at = document.createElement(`time`);
      at.style = "display: inline; margin-left: 1em";

      const date = new Date(
        /** An __integer__ that is number of __milliseconds__ since UNIX Epoch
          Who hurt you, person who chose this convention.
        */
        (0^print_api.updated_at_unix) * 1000);
      at.datetime = date.toISOString();
      at.innerText = date.toLocaleTimeString();

      d.appendChild(at);
    }

    return d;
  })());

  info.appendChild((() => {
    const d = document.createElement(`p`);
    d.innerText = `Label: ${print_api.printer_label.width}mm × ${print_api.printer_label.height}mm`;
    return d;
  })());

  /* Dev info:
  info.appendChild((() => {
    const d = document.createElement(`p`);
    d.innerText = `Label: ${JSON.stringify(print_api)}`;
    return d;
  })());
  /* */
}

async function preview_files(files) {
  const [file] = files || document.getElementById('zpl-api-file').files || [];

  if (file == undefined) {
    return;
  }

  const ext = file.name.split('.').slice(-1);
  const processor = job_by_img_type[file.type] || on_ext[ext] || error_reporter;

  const printer = document.getElementById('zpl-api-printer').value;
  const response = await fetch(`/api/v1/preview/${printer}`, {
    method: 'POST',
    body: JSON.stringify(await processor(file)),
    headers: {
      "Content-Type": "application/json",
    },
  });

  await show_file_info_from_respose(response);
}

async function show_file_info_from_respose(response) {
  async function regenerate_preview(element, file) {
    let uri = URL.createObjectURL(file);
    element.src = uri;
  }

  const data = await response.json();

  const preview = document.getElementById('zpl-preview');
  const el = document.getElementById('zpl-preview-template').content.firstElementChild;

  while (preview.children.length > data.pages.length) {
    preview.removeChild(preview.lastChild);
  }

  while (preview.children.length < data.pages.length) {
    preview.appendChild(el.cloneNode(true));
  }

  for (let i = 0; i < data.pages.length; i++) {
    const page = data.pages[i];
    const contents = await fetch(page);
    // This is a <picture><img> stack each so pivot down.
    regenerate_preview(preview.children[i].firstElementChild, await contents.blob());
  }
}

async function print_from_job_promise(printer, job) {
  const response = await fetch(`/api/v1/print/${printer}`, {
    method: 'POST',
    body: JSON.stringify(await job),
    headers: {
      "Content-Type": "application/json",
    },
  });

  document.getElementById('zpl-status').innerText = await response.text();
}

let onchange_printer = function(ev, info) {
  const info_el = document.getElementById('zpl-printer-info');
  const value = document.getElementById('zpl-api-printer').value;
  regenerate_printer_info(info_el, info?.[value]);
  // FIXME: should preview whatever mode we have chosen, not necessarily file..
  preview_files();
};

const job_by_img_type = {
  ['image/svg']: async function(file) {
    const data = await file.text();
    const copies = parseInt(document.getElementById('zpl-api-copies').value) || 1;
    return {'svg': { 'code': data, 'copies': copies } };
  },
  ['image/png']: async function(file) {
    const bytes = await file.arrayBuffer();
    const uri = encodeB64(new Uint8Array(bytes));
    const copies = parseInt(document.getElementById('zpl-api-copies').value) || 1;
    return {'image': { 'data': `data:application/png;base64,${uri}`, 'copies': copies }};
  },
  ['text/typst']: async function(file) {
    const data = await file.text();
    return {'typst': { 'code': data } };
  },
};

const on_ext = {
  ['svg']: job_by_img_type['image/svg'],
  ['png']: job_by_img_type['image/png'],
  ['typ']: job_by_img_type['text/typst'],
};

job_by_img_type['image/svg+xml'] = job_by_img_type['image/svg'];

document.getElementById('zpl-api-file').oninput = async function(ev) {
  if (ev.target.files) {
    document.getElementById('zpl-api-print').disabled = false;
    preview_files(ev.target.files);
  } else {
    document.getElementById('zpl-api-print').disabled = true;
  }
}

document.getElementById('zpl-api-print').onclick = function(ev) {
  const [file] = document.getElementById('zpl-api-file').files;

  if (file == undefined) {
    return;
  }

  const printer = document.getElementById('zpl-api-printer').value;

  const error_reporter = async function(file) {
    console.log(`Can't understand image type ${file.type}`);
  };

  const job_promise = (async function() {
    const ext = file.name.split('.').slice(-1);
    const processor = job_by_img_type[file.type] || on_ext[ext] || error_reporter;
    return await processor(file);
  })();

  print_from_job_promise(printer, job_promise);

  ev.preventDefault();
  return false;
}

window.addEventListener('load', async () => {
  const response = (await fetch("/api/v1/info"));
  const info = await response.json();

  zpl_global.info = info;
  populate_state_from_local_storage();

  const options = Object.entries(info)
    .map(([key, value]) => {
      let option = document.createElement('option');
      option.value = key;
      option.innerText = value.display_name || key;

      if (key == zpl_global?.configuration?.looked_at_printer) {
        option.selected = true;
      }

      // This is important contextual information when choosing a
      // printer. There may be better ways to display it. In particular, it
      // will also be part of the printer information display on selection
      // and this presentation may not be optimal during the choice.
      // For instance, filtering on this does not work semantically, the
      // choice may rely on the shape of the printable area which is a
      // refinement of the rectangular dimensions, margins etc.
      option.innerText += ` ${value.printer_label.width}mm × ${value.printer_label.height}mm`;
      return option.outerHTML;
    })
    .join('');

  const selinput = document.getElementById('zpl-api-printer');
  selinput.outerHTML = `<select id="zpl-api-printer" class="zpl-input-newline" type="text">${options}</select>`;

  reset_from_state();

  // Created a new element. Let's actually use that to bind the event.
  const selector = document.getElementById('zpl-api-printer');

  selector.onchange = (ev) => {
    indicate_printer_as_weak(ev.target.value);
    onchange_printer(ev, info);
  };

  // Or another default / preferred printer mechanism?
  if (selector.firstChild) {
    onchange_printer(null, info);
  }
});
