//! Item prices, read from the game's definitions as the server reads them: the release
//! client doesn't, and takes them from the shop. Every vehicle, module, shell, optional
//! device and equipment has a price, in a single currency, and may not be in the shop.
//!
//! Vehicles are priced in their nation's `list.xml`, shared modules in the
//! `components/<kind>.xml` defining them, the others in the vehicle defining them, and
//! shells in `components/shells.xml`. See `_readPriceForItem` in `items/vehicles.py`.

use std::collections::HashMap;
use std::io;

use wgtk::res::fs::ResFilesystem;
use wgtk::pxml::{self, Element};

use super::items::{IntCompactDescr, ItemType};
use super::item_defs::{self, NATIONS};


/// The currencies a price can be in other than credits, as `_xml.readPrice` reads them.
const CURRENCIES: &[&str] = &["gold", "crystal", "xp", "freeXP", "equipCoin"];

/// The module sections of a vehicle, with the components defining them and their type.
/// Guns are in their turret.
const MODULES: &[(&str, &str, ItemType)] = &[
    ("chassis", "chassis", ItemType::Chassis),
    ("engines", "engines", ItemType::Engine),
    ("fuelTanks", "fuelTanks", ItemType::FuelTank),
    ("radios", "radios", ItemType::Radio),
    ("turrets0", "turrets", ItemType::Turret),
];

/// The nation of optional devices and equipment, `nations.NONE_INDEX`.
const NO_NATION: u8 = 15;


/// An item's price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Price {
    /// `credits`, `gold`, `crystal`, `xp`, `freeXP` or `equipCoin`.
    pub currency: &'static str,
    pub amount: i64,
}

/// The prices of every item, and the items not in the shop.
#[derive(Debug, Default)]
pub struct ItemPrices {
    pub prices: Vec<(IntCompactDescr, Price)>,
    pub not_in_shop_descrs: Vec<IntCompactDescr>,
}

impl ItemPrices {

    pub fn load(fs: &ResFilesystem) -> io::Result<Self> {

        let mut prices = Self::default();

        for (nation, nation_name) in NATIONS.iter().enumerate() {

            let nation = nation as u8;
            let dir = format!("scripts/item_defs/vehicles/{nation_name}");

            // Each kind's ids by module name, guns included, and its shared modules.
            let mut ids = HashMap::new();
            for kind in MODULES.iter().map(|&(_, kind, item_type)| (kind, item_type)).chain([("guns", ItemType::Gun)]) {
                let components = item_defs::read_xml(fs, &format!("{dir}/components/{}.xml", kind.0))?;
                let kind_ids = components.get_child_element("ids").into_iter()
                    .flat_map(|ids| ids.iter_children_all())
                    .filter_map(|(name, id)| Some((name.clone(), id.as_integer()? as u16)))
                    .collect::<HashMap<_, _>>();
                for (name, module) in elements(components.get_child_element("shared")) {
                    if let Some(&id) = kind_ids.get(name) {
                        prices.add(IntCompactDescr { item_type: kind.1, nation, id }, module);
                    }
                }
                ids.insert(kind.0, kind_ids);
            }

            // Vehicles, and the modules they define themselves rather than share.
            let list = item_defs::read_xml(fs, &format!("{dir}/list.xml"))?;
            for (name, vehicle) in elements(Some(&list)) {
                let id = vehicle.get_child_integer("id")
                    .ok_or_else(|| item_defs::invalid(format!("no id for vehicle {name} in {nation_name}")))?;
                prices.add(IntCompactDescr {
                    item_type: ItemType::Vehicle,
                    nation,
                    id: id as u16,
                }, vehicle);
                let vehicle = item_defs::read_xml(fs, &format!("{dir}/{name}.xml"))?;
                for &(section, kind, item_type) in MODULES {
                    for (module_name, def) in local(vehicle.get_child_element(section)) {
                        prices.add(module_descr(&ids[kind], nation, item_type, module_name)?, def);
                    }
                }
                for (_, turret) in elements(vehicle.get_child_element("turrets0")) {
                    for (gun_name, gun) in local(turret.get_child_element("guns")) {
                        prices.add(module_descr(&ids["guns"], nation, ItemType::Gun, gun_name)?, gun);
                    }
                }
            }

            let shells = item_defs::read_xml(fs, &format!("{dir}/components/shells.xml"))?;
            for (_, shell) in elements(Some(&shells)) {
                if let Some(id) = shell.get_child_integer("id") {
                    prices.add(IntCompactDescr {
                        item_type: ItemType::Shell,
                        nation,
                        id: id as u16,
                    }, shell);
                }
            }

        }

        for (file, item_type) in [("optional_devices", ItemType::OptionalDevice), ("equipments", ItemType::Equipment)] {
            let artefacts = item_defs::read_xml(fs, &format!("scripts/item_defs/vehicles/common/{file}.xml"))?;
            for (_, artefact) in elements(Some(&artefacts)) {
                if let Some(id) = artefact.get_child_integer("id") {
                    prices.add(IntCompactDescr {
                        item_type,
                        nation: NO_NATION,
                        id: id as u16,
                    }, artefact);
                }
            }
        }

        Ok(prices)

    }

    /// Add an item from its definition, which prices it in credits unless it says
    /// otherwise, free if it says nothing.
    fn add(&mut self, compact_descr: IntCompactDescr, def: &Element) {
        // The price is an element only to hold its currency's marker.
        let (amount, currency) = match def.get_child("price") {
            Some(pxml::Value::Element(price)) => (price.value.as_integer(), CURRENCIES.iter().copied().find(|&currency| price.get_child(currency).is_some())),
            Some(price) => (price.as_integer(), None),
            None => (None, None),
        };
        self.prices.push((compact_descr, Price {
            currency: currency.unwrap_or("credits"),
            amount: amount.unwrap_or(0),
        }));
        if def.get_child_boolean("notInShop") == Some(true) {
            self.not_in_shop_descrs.push(compact_descr);
        }
    }

}

/// The descriptor of a nation's module, its id from those of its kind by name.
fn module_descr(ids: &HashMap<String, u16>, nation: u8, item_type: ItemType, name: &str) -> io::Result<IntCompactDescr> {
    let id = ids.get(name).copied()
        .ok_or_else(|| item_defs::invalid(format!("no id for {item_type:?} {name} in {}", NATIONS[usize::from(nation)])))?;
    Ok(IntCompactDescr { item_type, nation, id })
}

/// The child elements of a section, if any.
fn elements(section: Option<&Element>) -> impl Iterator<Item = (&str, &Element)> {
    section.into_iter().flat_map(Element::iter_child_elements)
}

/// The modules a vehicle's section defines, without those it shares: these are only
/// named `shared`, with what the vehicle changes of them if anything.
fn local(section: Option<&Element>) -> impl Iterator<Item = (&str, &Element)> {
    elements(section).filter(|(_, module)| module.value.as_string().map(str::trim) != Some("shared"))
}
