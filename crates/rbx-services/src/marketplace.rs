//! Marketplace policy, local catalogue, prompts and receipts.
//!
//! The deny policy never completes a purchase and never produces a receipt.
//! The local policy uses a user-supplied read-only catalogue for product and
//! ownership answers and writes receipt records to the data root. No real
//! currency or network request exists.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::datastore::Pages;
use crate::error::ServiceError;
use crate::root::{DataRoot, write_atomic};

/// The supported catalogue and receipt file format.
pub const MARKETPLACE_FORMAT: u32 = 1;
/// The maximum open prompts per player.
pub const PROMPTS_PER_PLAYER: usize = 1;

/// The host marketplace policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarketplacePolicy {
    /// No purchase can complete.
    #[default]
    Deny,
    /// Use the user-supplied catalogue.
    Local,
}

/// The catalogue purchase mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PurchaseMode {
    /// Approve when the balance covers the price.
    Auto,
    /// Always fail.
    #[default]
    Deny,
}

/// The product info type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoType {
    /// A developer product.
    Product,
    /// A game pass.
    GamePass,
    /// An asset.
    Asset,
    /// A bundle.
    Bundle,
    /// A subscription (unsupported offline).
    Subscription,
}

impl InfoType {
    /// The reflected name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Product => "Product",
            Self::GamePass => "GamePass",
            Self::Asset => "Asset",
            Self::Bundle => "Bundle",
            Self::Subscription => "Subscription",
        }
    }
}

/// One catalogue entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogItem {
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// Price in Robux.
    #[serde(default)]
    pub price: i64,
    /// Whether the item can be bought.
    #[serde(default = "default_true")]
    pub is_for_sale: bool,
    /// Icon asset id.
    #[serde(default)]
    pub icon_asset_id: Option<u64>,
}

fn default_true() -> bool {
    true
}

/// The read-only local catalogue.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MarketplaceCatalog {
    /// Format version.
    #[serde(default)]
    pub format: u32,
    /// Universe id.
    #[serde(default)]
    pub universe_id: u64,
    /// Prompt approval mode.
    #[serde(default)]
    pub purchase_mode: PurchaseMode,
    /// Simulated balances.
    #[serde(default)]
    pub robux: BTreeMap<u64, i64>,
    /// Developer products.
    #[serde(default)]
    pub products: BTreeMap<u64, CatalogItem>,
    /// Game passes.
    #[serde(default)]
    pub game_passes: BTreeMap<u64, CatalogItem>,
    /// Assets.
    #[serde(default)]
    pub assets: BTreeMap<u64, CatalogItem>,
    /// Bundles.
    #[serde(default)]
    pub bundles: BTreeMap<u64, CatalogItem>,
    /// Owned item ids per user.
    #[serde(default)]
    pub ownership: BTreeMap<u64, Vec<u64>>,
}

impl MarketplaceCatalog {
    /// Loads and validates a catalogue file.
    pub fn load(path: &Path) -> Result<Self, ServiceError> {
        let bytes = std::fs::read(path).map_err(|error| {
            ServiceError::symbolic(
                "MarketplaceService",
                format!("invalid marketplace catalogue: {error}"),
            )
        })?;
        let catalog: Self = serde_json::from_slice(&bytes).map_err(|_| {
            ServiceError::symbolic("MarketplaceService", "invalid marketplace catalogue")
        })?;
        if catalog.format != MARKETPLACE_FORMAT {
            return Err(ServiceError::symbolic(
                "MarketplaceService",
                "invalid marketplace catalogue",
            ));
        }
        Ok(catalog)
    }
}

/// Product information returned by `GetProductInfoAsync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductInfo {
    /// Display name.
    pub name: String,
    /// Description.
    pub description: Option<String>,
    /// Price in Robux.
    pub price_in_robux: i64,
    /// Whether for sale.
    pub is_for_sale: bool,
    /// Target id.
    pub target_id: u64,
    /// Developer product id, only for `Product`.
    pub product_id: Option<u64>,
    /// Icon asset id.
    pub icon_asset_id: u64,
}

/// A page of developer products.
pub type DeveloperProductPages = Pages<ProductInfo>;

/// One receipt record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    /// `purchase-` plus an 8-digit sequence.
    pub purchase_id: String,
    /// Buyer.
    pub player_id: u64,
    /// Developer product.
    pub product_id: u64,
    /// Place where bought.
    pub place_id_where_purchased: u64,
    /// Robux spent.
    pub currency_spent: i64,
    /// Currency enum value (Robux = 1).
    pub currency_type: i32,
    /// `open` or `granted`.
    pub status: String,
    /// Resolution time.
    pub created_ms: i64,
}

impl Receipt {
    /// The receipt information table fields the scripts see.
    pub fn info(&self) -> ReceiptInfo {
        ReceiptInfo {
            purchase_id: self.purchase_id.clone(),
            player_id: self.player_id,
            product_id: self.product_id,
            place_id_where_purchased: self.place_id_where_purchased,
            currency_spent: self.currency_spent,
            currency_type: self.currency_type,
        }
    }
}

/// The `receiptInfo` table contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptInfo {
    /// Purchase id.
    pub purchase_id: String,
    /// Buyer.
    pub player_id: u64,
    /// Developer product.
    pub product_id: u64,
    /// Place where bought.
    pub place_id_where_purchased: u64,
    /// Robux spent.
    pub currency_spent: i64,
    /// Currency enum value.
    pub currency_type: i32,
}

/// A `ProcessReceipt` decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptDecision {
    /// Mark the receipt granted.
    Granted,
    /// Leave it open for another trigger.
    NotProcessedYet,
}

/// One open prompt kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// A developer product.
    Product(u64),
    /// A game pass.
    GamePass(u64),
    /// An asset.
    Asset(u64),
    /// A bundle.
    Bundle(u64),
}

/// The finished event for a resolved prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketplaceEvent {
    /// `PromptProductPurchaseFinished(userId, productId, isPurchased)`.
    ProductFinished {
        /// Buyer.
        player: u64,
        /// Product.
        product_id: u64,
        /// Whether it succeeded.
        purchased: bool,
    },
    /// `PromptGamePassPurchaseFinished(player, gamePassId, wasPurchased)`.
    GamePassFinished {
        /// Buyer.
        player: u64,
        /// Pass.
        game_pass_id: u64,
        /// Whether it succeeded.
        purchased: bool,
    },
    /// `PromptPurchaseFinished(player, assetId, isPurchased)`.
    AssetFinished {
        /// Buyer.
        player: u64,
        /// Asset.
        asset_id: u64,
        /// Whether it succeeded.
        purchased: bool,
    },
    /// `PromptBundlePurchaseFinished(player, bundleId, wasPurchased)`.
    BundleFinished {
        /// Buyer.
        player: u64,
        /// Bundle.
        bundle_id: u64,
        /// Whether it succeeded.
        purchased: bool,
    },
    /// A receipt was created and should be processed.
    ReceiptCreated(ReceiptInfo),
}

#[derive(Debug, Serialize, Deserialize)]
struct ReceiptsFile {
    format: u32,
    #[serde(default)]
    next_purchase_seq: u64,
    #[serde(default)]
    receipts: Vec<Receipt>,
}

impl Default for ReceiptsFile {
    fn default() -> Self {
        Self {
            format: MARKETPLACE_FORMAT,
            next_purchase_seq: 1,
            receipts: Vec::new(),
        }
    }
}

/// One receipt handler registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptHandlerId(u64);

impl ReceiptHandlerId {
    /// The numeric identity.
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone)]
struct ReceiptHandler {
    id: ReceiptHandlerId,
    filter: Option<Vec<u64>>,
}

#[derive(Debug, Clone)]
struct OpenPrompt {
    player: u64,
    kind: PromptKind,
    place_id: u64,
}

/// The local MarketplaceService.
#[derive(Debug)]
pub struct MarketplaceService {
    root: DataRoot,
    policy: MarketplacePolicy,
    catalog: Option<MarketplaceCatalog>,
    balances: HashMap<u64, i64>,
    granted_passes: HashSet<(u64, u64)>,
    granted_assets: HashSet<(u64, u64)>,
    granted_bundles: HashSet<(u64, u64)>,
    present_players: HashSet<u64>,
    prompts: Vec<OpenPrompt>,
    handlers: Vec<ReceiptHandler>,
    next_handler: u64,
}

impl MarketplaceService {
    /// Creates a service.
    pub fn new(
        root: impl Into<PathBuf>,
        policy: MarketplacePolicy,
        catalog: Option<MarketplaceCatalog>,
    ) -> Self {
        let balances = catalog
            .as_ref()
            .map(|catalog| {
                catalog
                    .robux
                    .iter()
                    .map(|(player, balance)| (*player, *balance))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            root: DataRoot::new(root),
            policy,
            catalog,
            balances,
            granted_passes: HashSet::new(),
            granted_assets: HashSet::new(),
            granted_bundles: HashSet::new(),
            present_players: HashSet::new(),
            prompts: Vec::new(),
            handlers: Vec::new(),
            next_handler: 1,
        }
    }

    /// The data root.
    pub fn root(&self) -> &DataRoot {
        &self.root
    }

    /// The policy.
    pub fn policy(&self) -> MarketplacePolicy {
        self.policy
    }

    /// The catalogue, if any.
    pub fn catalog(&self) -> Option<&MarketplaceCatalog> {
        self.catalog.as_ref()
    }

    /// Records a player joining the local server.
    pub fn player_joined(&mut self, player: u64) {
        self.present_players.insert(player);
    }

    /// Removes a player and discards any open prompt without an event.
    pub fn player_left(&mut self, player: u64) {
        self.present_players.remove(&player);
        self.prompts.retain(|prompt| prompt.player != player);
    }

    /// The simulated balance.
    pub fn balance(&self, player: u64) -> Option<i64> {
        self.balances.get(&player).copied()
    }

    /// `GetProductInfoAsync`.
    pub fn get_product_info(
        &self,
        product_id: u64,
        info_type: InfoType,
    ) -> Result<ProductInfo, ServiceError> {
        if self.policy == MarketplacePolicy::Deny {
            return Err(ServiceError::symbolic(
                "MarketplaceService",
                format!("product information is not available offline (id {product_id})"),
            ));
        }
        let catalog = self.catalog.as_ref().ok_or_else(|| {
            ServiceError::symbolic(
                "MarketplaceService",
                format!("product {product_id} not found"),
            )
        })?;
        let item = match info_type {
            InfoType::Product => catalog.products.get(&product_id),
            InfoType::GamePass => catalog.game_passes.get(&product_id),
            InfoType::Asset | InfoType::Bundle | InfoType::Subscription => {
                return Err(ServiceError::symbolic(
                    "MarketplaceService",
                    format!("infoType {} is not available offline", info_type.name()),
                ));
            }
        };
        let Some(item) = item else {
            return Err(ServiceError::symbolic(
                "MarketplaceService",
                format!("product {product_id} not found"),
            ));
        };
        Ok(ProductInfo {
            name: item.name.clone(),
            description: item.description.clone(),
            price_in_robux: item.price,
            is_for_sale: item.is_for_sale,
            target_id: product_id,
            product_id: (info_type == InfoType::Product).then_some(product_id),
            icon_asset_id: item.icon_asset_id.unwrap_or(0),
        })
    }

    /// `GetDeveloperProductsAsync`.
    pub fn developer_products(&self) -> DeveloperProductPages {
        if self.policy == MarketplacePolicy::Deny {
            return DeveloperProductPages::new(Vec::new());
        }
        let Some(catalog) = &self.catalog else {
            return DeveloperProductPages::new(Vec::new());
        };
        let products: Vec<ProductInfo> = catalog
            .products
            .iter()
            .map(|(id, item)| ProductInfo {
                name: item.name.clone(),
                description: item.description.clone(),
                price_in_robux: item.price,
                is_for_sale: item.is_for_sale,
                target_id: *id,
                product_id: Some(*id),
                icon_asset_id: item.icon_asset_id.unwrap_or(0),
            })
            .collect();
        DeveloperProductPages::new(vec![(products, String::new())])
    }

    /// `UserOwnsGamePassAsync`.
    pub fn user_owns_game_pass(&self, player: u64, game_pass_id: u64) -> bool {
        if self.policy == MarketplacePolicy::Deny {
            return false;
        }
        if self.granted_passes.contains(&(player, game_pass_id)) {
            return true;
        }
        self.catalog
            .as_ref()
            .and_then(|catalog| catalog.ownership.get(&player))
            .is_some_and(|owned| owned.contains(&game_pass_id))
    }

    /// `PlayerOwnsAssetAsync`.
    pub fn player_owns_asset(&self, player: u64, asset_id: u64) -> bool {
        if self.policy == MarketplacePolicy::Deny {
            return false;
        }
        if self.granted_assets.contains(&(player, asset_id)) {
            return true;
        }
        self.catalog
            .as_ref()
            .and_then(|catalog| catalog.assets.get(&asset_id))
            .is_some()
            && self.owned_by(player, asset_id)
    }

    /// `PlayerOwnsBundleAsync`.
    pub fn player_owns_bundle(&self, player: u64, bundle_id: u64) -> bool {
        if self.policy == MarketplacePolicy::Deny {
            return false;
        }
        if self.granted_bundles.contains(&(player, bundle_id)) {
            return true;
        }
        self.catalog
            .as_ref()
            .and_then(|catalog| catalog.bundles.get(&bundle_id))
            .is_some()
            && self.owned_by(player, bundle_id)
    }

    fn owned_by(&self, player: u64, item: u64) -> bool {
        self.catalog
            .as_ref()
            .and_then(|catalog| catalog.ownership.get(&player))
            .is_some_and(|owned| owned.contains(&item))
    }

    /// Schedules a product purchase prompt. A second prompt for the same
    /// player is ignored.
    pub fn prompt_product_purchase(
        &mut self,
        player: u64,
        product_id: u64,
        place_id: u64,
    ) -> Option<u64> {
        self.push_prompt(player, PromptKind::Product(product_id), place_id)
    }

    /// Schedules a game pass prompt.
    pub fn prompt_game_pass_purchase(&mut self, player: u64, game_pass_id: u64) -> Option<u64> {
        self.push_prompt(player, PromptKind::GamePass(game_pass_id), 0)
    }

    /// Schedules an asset prompt.
    pub fn prompt_purchase(&mut self, player: u64, asset_id: u64) -> Option<u64> {
        self.push_prompt(player, PromptKind::Asset(asset_id), 0)
    }

    /// Schedules a bundle prompt.
    pub fn prompt_bundle_purchase(&mut self, player: u64, bundle_id: u64) -> Option<u64> {
        self.push_prompt(player, PromptKind::Bundle(bundle_id), 0)
    }

    fn push_prompt(&mut self, player: u64, kind: PromptKind, place_id: u64) -> Option<u64> {
        if self
            .prompts
            .iter()
            .filter(|prompt| prompt.player == player)
            .count()
            >= PROMPTS_PER_PLAYER
        {
            return None;
        }
        self.prompts.push(OpenPrompt {
            player,
            kind,
            place_id,
        });
        Some(self.prompts.len() as u64)
    }

    /// Resolves all prompts at the next Heartbeat.
    pub fn resolve_prompts(&mut self, now_ms: i64) -> Vec<MarketplaceEvent> {
        let prompts = std::mem::take(&mut self.prompts);
        let mut events = Vec::new();
        for prompt in prompts {
            if !self.present_players.contains(&prompt.player) {
                continue;
            }
            match prompt.kind {
                PromptKind::Product(product_id) => {
                    let Some((item, price)) = self.product_price(product_id) else {
                        events.push(MarketplaceEvent::ProductFinished {
                            player: prompt.player,
                            product_id,
                            purchased: false,
                        });
                        continue;
                    };
                    if self.policy == MarketplacePolicy::Deny
                        || !self.approves(prompt.player, item, price)
                    {
                        events.push(MarketplaceEvent::ProductFinished {
                            player: prompt.player,
                            product_id,
                            purchased: false,
                        });
                        continue;
                    }
                    match self.create_receipt(
                        now_ms,
                        prompt.player,
                        product_id,
                        prompt.place_id,
                        price,
                    ) {
                        Ok(receipt) => {
                            self.balances
                                .entry(prompt.player)
                                .and_modify(|balance| *balance = balance.saturating_sub(price));
                            events.push(MarketplaceEvent::ProductFinished {
                                player: prompt.player,
                                product_id,
                                purchased: true,
                            });
                            events.push(MarketplaceEvent::ReceiptCreated(receipt.info()));
                        }
                        Err(_) => {
                            events.push(MarketplaceEvent::ProductFinished {
                                player: prompt.player,
                                product_id,
                                purchased: false,
                            });
                        }
                    }
                }
                PromptKind::GamePass(game_pass_id) => {
                    let purchased = self.policy == MarketplacePolicy::Local
                        && !self.user_owns_game_pass(prompt.player, game_pass_id)
                        && self
                            .catalog
                            .as_ref()
                            .and_then(|catalog| catalog.game_passes.get(&game_pass_id))
                            .is_some_and(|item| self.approves(prompt.player, item, item.price));
                    if purchased {
                        self.balances.entry(prompt.player).and_modify(|balance| {
                            *balance = balance.saturating_sub(
                                self.catalog
                                    .as_ref()
                                    .and_then(|catalog| catalog.game_passes.get(&game_pass_id))
                                    .map_or(0, |item| item.price),
                            )
                        });
                        self.granted_passes.insert((prompt.player, game_pass_id));
                    }
                    events.push(MarketplaceEvent::GamePassFinished {
                        player: prompt.player,
                        game_pass_id,
                        purchased,
                    });
                }
                PromptKind::Asset(asset_id) => {
                    let purchased = self.policy == MarketplacePolicy::Local
                        && !self.granted_assets.contains(&(prompt.player, asset_id))
                        && self
                            .catalog
                            .as_ref()
                            .and_then(|catalog| catalog.assets.get(&asset_id))
                            .is_some_and(|item| self.approves(prompt.player, item, item.price));
                    if purchased {
                        if let Some(item) = self
                            .catalog
                            .as_ref()
                            .and_then(|catalog| catalog.assets.get(&asset_id))
                        {
                            self.balances.entry(prompt.player).and_modify(|balance| {
                                *balance = balance.saturating_sub(item.price)
                            });
                        }
                        self.granted_assets.insert((prompt.player, asset_id));
                    }
                    events.push(MarketplaceEvent::AssetFinished {
                        player: prompt.player,
                        asset_id,
                        purchased,
                    });
                }
                PromptKind::Bundle(bundle_id) => {
                    let purchased = self.policy == MarketplacePolicy::Local
                        && !self.granted_bundles.contains(&(prompt.player, bundle_id))
                        && self
                            .catalog
                            .as_ref()
                            .and_then(|catalog| catalog.bundles.get(&bundle_id))
                            .is_some_and(|item| self.approves(prompt.player, item, item.price));
                    if purchased {
                        if let Some(item) = self
                            .catalog
                            .as_ref()
                            .and_then(|catalog| catalog.bundles.get(&bundle_id))
                        {
                            self.balances.entry(prompt.player).and_modify(|balance| {
                                *balance = balance.saturating_sub(item.price)
                            });
                        }
                        self.granted_bundles.insert((prompt.player, bundle_id));
                    }
                    events.push(MarketplaceEvent::BundleFinished {
                        player: prompt.player,
                        bundle_id,
                        purchased,
                    });
                }
            }
        }
        events
    }

    fn product_price(&self, product_id: u64) -> Option<(&CatalogItem, i64)> {
        let item = self.catalog.as_ref()?.products.get(&product_id)?;
        Some((item, item.price))
    }

    fn approves(&self, player: u64, item: &CatalogItem, price: i64) -> bool {
        let auto = self
            .catalog
            .as_ref()
            .is_some_and(|catalog| catalog.purchase_mode == PurchaseMode::Auto);
        auto && item.is_for_sale && self.balances.get(&player).copied().unwrap_or(0) >= price
    }

    fn create_receipt(
        &self,
        now_ms: i64,
        player: u64,
        product_id: u64,
        place_id: u64,
        price: i64,
    ) -> Result<Receipt, ServiceError> {
        let root = self.root.clone();
        root.with_lock("marketplace/receipts", || {
            let mut file = read_receipts(&root)?;
            let sequence = file.next_purchase_seq.max(1);
            file.next_purchase_seq = sequence.saturating_add(1);
            let receipt = Receipt {
                purchase_id: format!("purchase-{sequence:08}"),
                player_id: player,
                product_id,
                place_id_where_purchased: place_id,
                currency_spent: price,
                currency_type: 1,
                status: "open".to_owned(),
                created_ms: now_ms,
            };
            file.receipts.push(receipt.clone());
            write_receipts(&root, &file)?;
            Ok(receipt)
        })
    }

    /// The open receipts for one player in sequence order.
    pub fn open_receipts_for(&self, player: u64) -> Result<Vec<ReceiptInfo>, ServiceError> {
        let file = read_receipts(&self.root)?;
        Ok(file
            .receipts
            .into_iter()
            .filter(|receipt| receipt.player_id == player && receipt.status == "open")
            .map(|receipt| receipt.info())
            .collect())
    }

    /// Records a `ProcessReceipt` decision. The receipt stays in the file.
    pub fn record_receipt_decision(
        &self,
        purchase_id: &str,
        decision: ReceiptDecision,
    ) -> Result<bool, ServiceError> {
        let root = self.root.clone();
        root.with_lock("marketplace/receipts", || {
            let mut file = read_receipts(&root)?;
            let Some(receipt) = file
                .receipts
                .iter_mut()
                .find(|receipt| receipt.purchase_id == purchase_id)
            else {
                return Ok(false);
            };
            receipt.status = match decision {
                ReceiptDecision::Granted => "granted",
                ReceiptDecision::NotProcessedYet => "open",
            }
            .to_owned();
            write_receipts(&root, &file)?;
            Ok(true)
        })
    }

    /// Auto-acknowledges a receipt when no handler exists.
    pub fn acknowledge_receipt(&self, purchase_id: &str) -> Result<bool, ServiceError> {
        self.record_receipt_decision(purchase_id, ReceiptDecision::Granted)
    }

    /// Registers a developer-product receipt handler.
    ///
    /// A filtered handler matches only the listed ids; `None` is catch-all.
    pub fn bind_receipt_handler(
        &mut self,
        filter: Option<Vec<u64>>,
    ) -> Result<ReceiptHandlerId, ServiceError> {
        if let Some(filter) = &filter {
            for product in filter {
                if self.handlers.iter().any(|handler| {
                    handler
                        .filter
                        .as_ref()
                        .is_some_and(|ids| ids.contains(product))
                }) {
                    return Err(ServiceError::symbolic(
                        "BindReceiptHandler",
                        "handler already registered",
                    ));
                }
            }
        } else if self.handlers.iter().any(|handler| handler.filter.is_none()) {
            return Err(ServiceError::symbolic(
                "BindReceiptHandler",
                "handler already registered",
            ));
        }
        let id = ReceiptHandlerId(self.next_handler);
        self.next_handler += 1;
        self.handlers.push(ReceiptHandler { id, filter });
        Ok(id)
    }

    /// Unregisters a handler.
    pub fn unbind_receipt_handler(&mut self, id: ReceiptHandlerId) {
        self.handlers.retain(|handler| handler.id != id);
    }

    /// The handler that should receive a product receipt.
    pub fn handler_for(&self, product_id: u64) -> Option<ReceiptHandlerId> {
        self.handlers
            .iter()
            .find(|handler| {
                handler
                    .filter
                    .as_ref()
                    .is_some_and(|ids| ids.contains(&product_id))
            })
            .or_else(|| {
                self.handlers
                    .iter()
                    .find(|handler| handler.filter.is_none())
            })
            .map(|handler| handler.id)
    }

    /// Server-only `ProcessReceipt` assignment check.
    pub fn check_process_receipt_assignment(
        &self,
        context: crate::http::Context,
    ) -> Result<(), ServiceError> {
        if context == crate::http::Context::Client {
            Err(ServiceError::symbolic(
                "MarketplaceService",
                "ProcessReceipt can only be set from the server",
            ))
        } else {
            Ok(())
        }
    }

    /// The canonical invalid `ProcessReceipt` return error.
    pub fn invalid_receipt_decision() -> ServiceError {
        ServiceError::symbolic("ProcessReceipt", "must return Enum.ProductPurchaseDecision")
    }

    /// The canonical unsupported receipt-type error.
    pub fn unsupported_receipt_type() -> ServiceError {
        ServiceError::symbolic(
            "BindReceiptHandler",
            "receipt type is not available in the local engine",
        )
    }

    /// The canonical unsupported-method error.
    pub fn unsupported(method: &str) -> ServiceError {
        ServiceError::symbolic(
            "MarketplaceService",
            format!("{method} is not available in the local engine."),
        )
    }
}

fn read_receipts(root: &DataRoot) -> Result<ReceiptsFile, ServiceError> {
    let file = root.read_json::<ReceiptsFile>("marketplace/receipts.json")?;
    match file {
        Some(file) if file.format == MARKETPLACE_FORMAT => Ok(file),
        Some(_) => Err(ServiceError::symbolic(
            "InternalServerError",
            "the local service backend is corrupted",
        )),
        None => Ok(ReceiptsFile::default()),
    }
}

fn write_receipts(root: &DataRoot, file: &ReceiptsFile) -> Result<(), ServiceError> {
    let bytes = serde_json::to_vec(file).map_err(|_| ServiceError::internal())?;
    write_atomic(&root.join("marketplace/receipts.json"), &bytes)
        .map_err(|error| ServiceError::symbolic("InternalServerError", error.to_string()))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::http::Context;

    const T0: i64 = 1_735_689_600_000;
    static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

    fn temp_root() -> PathBuf {
        let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rbx-services-marketplace-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("temp root");
        path
    }

    fn item(name: &str, price: i64) -> CatalogItem {
        CatalogItem {
            name: name.to_owned(),
            description: Some(format!("{name} description")),
            price,
            is_for_sale: true,
            icon_asset_id: Some(10),
        }
    }

    fn catalog(balance: i64) -> MarketplaceCatalog {
        let mut products = BTreeMap::new();
        products.insert(100, item("100 Coins", 10));
        products.insert(200, item("200 Coins", 20));
        let mut game_passes = BTreeMap::new();
        game_passes.insert(456, item("VIP", 25));
        let mut robux = BTreeMap::new();
        robux.insert(1234, balance);
        let mut ownership = BTreeMap::new();
        ownership.insert(1234, vec![456]);
        MarketplaceCatalog {
            format: MARKETPLACE_FORMAT,
            universe_id: 1,
            purchase_mode: PurchaseMode::Auto,
            robux,
            products,
            game_passes,
            assets: BTreeMap::new(),
            bundles: BTreeMap::new(),
            ownership,
        }
    }

    fn service(balance: i64) -> (PathBuf, MarketplaceService) {
        let root = temp_root();
        let mut service =
            MarketplaceService::new(&root, MarketplacePolicy::Local, Some(catalog(balance)));
        service.player_joined(1234);
        (root, service)
    }

    #[test]
    fn product_information_and_ownership() {
        let (root, service) = service(500);
        let info = service
            .get_product_info(100, InfoType::Product)
            .expect("info");
        assert_eq!(info.name, "100 Coins");
        assert_eq!(info.price_in_robux, 10);
        assert!(info.is_for_sale);
        assert_eq!(info.product_id, Some(100));
        assert_eq!(info.target_id, 100);
        assert_eq!(info.icon_asset_id, 10);
        assert_eq!(
            service
                .get_product_info(999, InfoType::Product)
                .expect_err("missing")
                .to_string(),
            "MarketplaceService: product 999 not found"
        );
        assert_eq!(
            service
                .get_product_info(100, InfoType::Subscription)
                .expect_err("type")
                .to_string(),
            "MarketplaceService: infoType Subscription is not available offline"
        );
        assert_eq!(
            service
                .get_product_info(100, InfoType::Asset)
                .expect_err("asset type")
                .to_string(),
            "MarketplaceService: infoType Asset is not available offline"
        );
        assert!(service.user_owns_game_pass(1234, 456));
        assert!(!service.user_owns_game_pass(1234, 999));
        assert!(!service.player_owns_asset(1234, 1));
        let products = service.developer_products();
        assert_eq!(products.current_page().len(), 2);
        assert!(products.is_finished());

        let deny = MarketplaceService::new(&root, MarketplacePolicy::Deny, None);
        assert_eq!(
            deny.get_product_info(100, InfoType::Product)
                .expect_err("offline")
                .to_string(),
            "MarketplaceService: product information is not available offline (id 100)"
        );
        assert!(!deny.user_owns_game_pass(1234, 456));
        assert!(deny.developer_products().current_page().is_empty());
        assert!(deny.developer_products().is_finished());
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn product_prompt_receipt_and_decisions() {
        let (root, mut service) = service(500);
        assert!(service.prompt_product_purchase(1234, 100, 1).is_some());
        // A second prompt for the same player is ignored.
        assert!(service.prompt_product_purchase(1234, 200, 1).is_none());
        let events = service.resolve_prompts(T0);
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0],
            MarketplaceEvent::ProductFinished {
                player: 1234,
                product_id: 100,
                purchased: true
            }
        );
        let MarketplaceEvent::ReceiptCreated(receipt) = &events[1] else {
            panic!("expected receipt");
        };
        assert_eq!(receipt.purchase_id, "purchase-00000001");
        assert_eq!(receipt.player_id, 1234);
        assert_eq!(receipt.product_id, 100);
        assert_eq!(receipt.place_id_where_purchased, 1);
        assert_eq!(receipt.currency_spent, 10);
        assert_eq!(receipt.currency_type, 1);
        assert_eq!(service.balance(1234), Some(490));
        let open = service.open_receipts_for(1234).expect("receipts");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].purchase_id, "purchase-00000001");
        assert!(
            service
                .record_receipt_decision("purchase-00000001", ReceiptDecision::Granted)
                .expect("grant")
        );
        assert!(
            service
                .open_receipts_for(1234)
                .expect("receipts")
                .is_empty()
        );
        assert!(
            service
                .record_receipt_decision("purchase-00000001", ReceiptDecision::Granted)
                .expect("idempotent")
        );

        // A new prompt gets the next receipt id and stays open on
        // NotProcessedYet.
        service
            .prompt_product_purchase(1234, 200, 1)
            .expect("prompt");
        let events = service.resolve_prompts(T0 + 100);
        let MarketplaceEvent::ReceiptCreated(receipt) = &events[1] else {
            panic!("expected receipt");
        };
        assert_eq!(receipt.purchase_id, "purchase-00000002");
        assert!(
            service
                .record_receipt_decision("purchase-00000002", ReceiptDecision::NotProcessedYet)
                .expect("kept open")
        );
        assert_eq!(service.open_receipts_for(1234).expect("receipts").len(), 1);
        assert!(
            service
                .acknowledge_receipt("purchase-00000002")
                .expect("ack")
        );
        assert!(
            service
                .open_receipts_for(1234)
                .expect("receipts")
                .is_empty()
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn failed_prompts_do_not_charge_or_create_receipts() {
        let (root, mut service) = service(5);
        service
            .prompt_product_purchase(1234, 100, 1)
            .expect("prompt");
        let events = service.resolve_prompts(T0);
        assert_eq!(
            events,
            vec![MarketplaceEvent::ProductFinished {
                player: 1234,
                product_id: 100,
                purchased: false
            }]
        );
        assert_eq!(service.balance(1234), Some(5));
        assert!(
            service
                .open_receipts_for(1234)
                .expect("receipts")
                .is_empty()
        );

        service
            .prompt_game_pass_purchase(1234, 456)
            .expect("prompt");
        let events = service.resolve_prompts(T0 + 100);
        assert_eq!(
            events,
            vec![MarketplaceEvent::GamePassFinished {
                player: 1234,
                game_pass_id: 456,
                purchased: false
            }]
        );
        assert_eq!(service.balance(1234), Some(5));

        // A prompt for a player who left is discarded without an event.
        service
            .prompt_product_purchase(1234, 100, 1)
            .expect("prompt");
        service.player_left(1234);
        assert!(service.resolve_prompts(T0 + 200).is_empty());

        let deny_root = temp_root();
        let mut deny = MarketplaceService::new(&deny_root, MarketplacePolicy::Deny, None);
        deny.player_joined(1234);
        deny.prompt_product_purchase(1234, 100, 1).expect("prompt");
        assert_eq!(
            deny.resolve_prompts(T0),
            vec![MarketplaceEvent::ProductFinished {
                player: 1234,
                product_id: 100,
                purchased: false
            }]
        );
        assert!(deny.open_receipts_for(1234).expect("receipts").is_empty());
        std::fs::remove_dir_all(root).expect("cleanup");
        std::fs::remove_dir_all(deny_root).expect("cleanup");
    }

    #[test]
    fn receipt_handlers_and_unsupported_members() {
        let (root, mut service) = service(500);
        let filtered = service
            .bind_receipt_handler(Some(vec![100]))
            .expect("filtered");
        let catch_all = service.bind_receipt_handler(None).expect("catch-all");
        assert_eq!(service.handler_for(100), Some(filtered));
        assert_eq!(service.handler_for(200), Some(catch_all));
        assert_eq!(
            service
                .bind_receipt_handler(Some(vec![100]))
                .expect_err("duplicate")
                .to_string(),
            "BindReceiptHandler: handler already registered"
        );
        assert_eq!(
            service
                .bind_receipt_handler(None)
                .expect_err("duplicate catch-all")
                .to_string(),
            "BindReceiptHandler: handler already registered"
        );
        service.unbind_receipt_handler(filtered);
        assert_eq!(service.handler_for(100), Some(catch_all));
        assert_eq!(
            service
                .check_process_receipt_assignment(Context::Client)
                .expect_err("client")
                .to_string(),
            "MarketplaceService: ProcessReceipt can only be set from the server"
        );
        assert!(
            service
                .check_process_receipt_assignment(Context::Server)
                .is_ok()
        );
        assert_eq!(
            MarketplaceService::unsupported("PromptPremiumPurchase").to_string(),
            "MarketplaceService: PromptPremiumPurchase is not available in the local engine."
        );
        std::fs::remove_dir_all(root).expect("cleanup");
    }
}
