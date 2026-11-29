use std::collections::HashMap;

use corten::{
    Mode, Refusal,
    http::{HeaderValue, StatusCode, header},
    prelude::*,
};

use super::{
    catalog::{self, Condition, Product, ProductLine, ProductOrder, Scope, Set, Shown},
    pending::{self, Place, Totals},
    queue::{self, CostRate, NotQueued, Queue, QueueInput},
    stock,
    url::{self, Selection},
    views::{
        BATCHES_EVERY, BackgroundBatches, ClearConfirm, CountForm, Counted, IntakeError,
        IntakeScreen, ListingParts, QueueForm, QueueNotice, QueueTotals, Queuing, UnqueuedCounts,
        label,
    },
};
use crate::{
    database::Database,
    features::{batch_pricing::market::TcgPlayerMarket, inventory_economics::estimate},
    js_number,
    layout::Layout,
    tcgplayer::TcgPlayer,
};

/// Everything the screen draws for a selection: what it lists, the product lines to choose from,
/// and the counts not yet queued.
pub struct Screen {
    pub listing: Listing,
    pub lines: Vec<ProductLine>,
    pub quantities: HashMap<i32, i32>,
    pub totals: Totals,
}

impl Screen {
    pub async fn read(db: &Database, selection: &Selection) -> sqlx::Result<Screen> {
        let (lines, quantities, listing) = tokio::try_join!(
            catalog::product_lines(db),
            pending::quantities(db),
            Listing::read(db, selection)
        )?;
        Ok(Screen {
            listing,
            lines,
            totals: Totals::of(&quantities),
            quantities,
        })
    }
}

/// What the screen lists for a selection: the line's sets and the set chosen, the products the
/// filters keep, and how many of their SKUs the store has in stock. Nothing in it changes with the
/// counts or the batches, so a set's answer with JavaScript reads this alone, and the browser can
/// keep it.
pub struct Listing {
    pub selection: Selection,
    pub line: i32,
    pub sets: Vec<Set>,
    pub set: Option<i32>,
    pub scope: Scope,
    pub condition: Condition,
    /// Every product the filters keep, by name, A to Z, before the search: the set's, or those
    /// found across sets. The page brings them all for its script.
    pub listed: Vec<Product>,
    /// The page of products shown.
    pub products: Vec<Product>,
    /// Which page that is, of how many, and how many products match in all.
    pub page: usize,
    pub pages: usize,
    pub matched: usize,
    /// The copies in stock of each listed SKU that has any, or None when it cannot be known.
    pub stock: Option<HashMap<i32, i32>>,
}

impl Listing {
    pub async fn read(db: &Database, selection: &Selection) -> sqlx::Result<Listing> {
        let line = selection.line.unwrap_or(catalog::DEFAULT_PRODUCT_LINE);
        let sets = catalog::sets(db, line).await?;
        let set = selection
            .set
            .filter(|id| sets.iter().any(|s| s.id == *id))
            .or_else(|| sets.first().map(|s| s.id));
        let scope = selection.scope.unwrap_or_default();
        let mut selection = selection.clone();
        let year_sets = selection
            .year
            .filter(|_| scope == Scope::AllSets)
            .and_then(|year| {
                let ids: Vec<i32> = sets
                    .iter()
                    .filter(|set| set.release_year() == Some(year))
                    .map(|set| set.id)
                    .collect();
                (!ids.is_empty()).then_some(ids)
            });
        if year_sets.is_none() {
            selection.year = None;
        }
        let search = selection.search.as_deref().unwrap_or("").trim();
        let skus = match (scope, set) {
            (Scope::AllSets, _) => {
                catalog::search_skus(db, line, search, year_sets.as_deref()).await?
            }
            (Scope::Set, Some(set)) => catalog::set_skus(db, line, set).await?,
            (Scope::Set, None) => Vec::new(),
        };
        let shown = Shown {
            product_type: selection.product_type.unwrap_or_default(),
            languages: &selection.language,
        };
        let listed = catalog::products(skus, &shown);
        let found = match scope {
            Scope::Set => catalog::search(&listed, search),
            Scope::AllSets => listed.iter().collect(),
        };
        let found = selection.sort.unwrap_or(ProductOrder::Name).apply(found);
        let matched = found.len();
        let (products, page, pages) = catalog::page_of(
            found,
            selection.page.unwrap_or(1),
            selection.rows.unwrap_or_default(),
        );
        let products = products.into_iter().cloned().collect();
        let skus: Vec<i32> = listed.iter().flat_map(Product::all_skus).collect();
        let stock = stock::in_stock(db, &skus).await;
        Ok(Listing {
            line,
            sets,
            set,
            scope,
            condition: selection.condition.unwrap_or_default(),
            selection,
            listed,
            products,
            page,
            pages,
            matched,
            stock,
        })
    }
}

/// How long the browser keeps a set's answer: choosing a set seen this long ago draws it with no
/// request. It holds the catalog, which changes when the catalog is loaded again, not while
/// counting, and the stock, which changes when inventory is refreshed or a batch is published, so
/// a set seen again may show stock up to this old.
const LISTING_KEPT: &str = "private, max-age=300";

/// The screen for the filters in the query. With JavaScript the filters are a GET `data-patch`
/// form, answered with what changes with them ([`ListingParts`]), read without the product lines,
/// the counts or the batches, which the page on the screen already shows; the script draws the
/// rows from it with the counts it holds.
pub async fn show(
    req: Req,
    State(db): State<Database>,
    Params(at): Params<url::InventoryManager>,
) -> HtmlResult {
    if req.mode != Mode::Action {
        return page(&req, &db, &at.selection, &Drawn::default()).await;
    }
    let listing = Listing::read(&db, &at.selection).await?;
    let mut answer = req.patch(ListingParts { listing: &listing })?;
    answer.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(LISTING_KEPT),
    );
    Ok(answer)
}

/// What a page is drawn with besides the stored state: its status, a refused change, and the queue
/// form as sent with its errors. What the last queue did is the layout's notice.
#[derive(Default)]
struct Drawn<'a> {
    status: StatusCode,
    error: Option<&'a str>,
    input: Option<&'a QueueInput>,
    errors: Option<&'a Errors>,
}

/// The whole screen for `selection`.
async fn page(req: &Req, db: &Database, selection: &Selection, drawn: &Drawn<'_>) -> HtmlResult {
    let (screen, batches) = tokio::join!(Screen::read(db, selection), queue::batches(db));
    let screen = screen?;
    let (fresh, none) = (QueueInput::new(), Errors::new());
    let queuing = Queuing {
        batches: batches.as_ref().map_err(String::as_str),
        input: drawn.input.unwrap_or(&fresh),
        errors: drawn.errors.unwrap_or(&none),
    };
    req.page_with_status(
        drawn.status,
        html! {
            <Layout req={req} title="Inventory Manager" head="">
                <IntakeScreen screen={&screen} error={drawn.error} queuing={&queuing} />
            </Layout>
        },
    )
}

/// A SKU's count as its form sends it: the SKU, the count as typed, the count the server last
/// answered (so a count changed meanwhile is refused), and the key the change is applied once by.
#[derive(Clone, Debug, Fields)]
pub struct CountInput {
    pub sku: i32,
    pub quantity: String,
    pub seen: u32,
    pub submit: SubmitKey,
}

impl CountInput {
    /// The count typed, read as the screen's script reads it (`Number.parseInt`, never below
    /// zero, nothing readable is zero), so a form sent without the script counts the same. Text,
    /// not an `Entry`, which reads HTML's number syntax and would refuse `1.5` and `abc`.
    pub fn quantity(&self) -> Result<u32, String> {
        typed_count(&self.quantity)
    }
}

fn typed_count(text: &str) -> Result<u32, String> {
    let typed = js_number::parse_int(text).unwrap_or(0.0).max(0.0);
    if typed > f64::from(i32::MAX) {
        return Err(format!("A count of {typed} is too large."));
    }
    Ok(typed as u32)
}

/// The SKU's form with the count stored, the totals, and what went wrong, if anything. Without
/// JavaScript, the screen again, with why when the change was refused.
pub async fn count(
    req: Req,
    State(db): State<Database>,
    Params(at): Params<url::Count>,
    Form(input): Form<CountInput>,
) -> HtmlResult {
    let (product, condition) = catalog::counted(&db, input.sku)
        .await?
        .ok_or_else(corten::Error::not_found)?;
    let place = Place {
        product_line_id: product.product_line_id,
        set_id: product.set_id,
        product_id: product.product_id,
    };
    let market = TcgPlayerMarket(TcgPlayer::new(db.clone()));
    let applied = match input.quantity() {
        Ok(quantity) => {
            pending::set(
                &db,
                &market,
                input.submit.as_str(),
                input.sku,
                place,
                quantity,
                input.seen,
            )
            .await
        }
        Err(message) => Err(message),
    };
    if req.mode != Mode::Action {
        return match applied {
            Ok(_) => req.redirect(&url::InventoryManager {
                selection: at.selection,
            }),
            Err(message) => {
                let drawn = Drawn {
                    status: StatusCode::CONFLICT,
                    error: Some(&message),
                    ..Drawn::default()
                };
                page(&req, &db, &at.selection, &drawn).await
            }
        };
    }
    let quantities = pending::quantities(&db).await?;
    let stored = quantities.get(&input.sku).copied().unwrap_or(0);
    let totals = Totals::of(&quantities);
    let label = label(&product, condition);
    let counted = Counted {
        sku: input.sku,
        label: &label,
    };
    let field = html! {
        <CountForm counted={&counted} quantity={stored} selection={&at.selection} />
        <QueueTotals totals={totals} counted={&queue::fingerprint(&quantities)} />
        <ClearConfirm selection={&at.selection} totals={totals} />
        <UnqueuedCounts quantities={&quantities} />
    };
    match applied {
        Ok(_) => req.patch(html! {
            {field}
            <IntakeError message={None} />
        }),
        Err(message) => req.patch_with_status(
            StatusCode::CONFLICT,
            html! {
                {field}
                <IntakeError message={Some(&message)} />
            },
        ),
    }
}

#[derive(Fields)]
pub struct ClearInput {
    pub submit: SubmitKey,
}

/// Every count not yet queued removed; queued batches keep theirs. With JavaScript, the totals
/// and the counts as they are now, which the script writes into the rows on the page, as a
/// queue's answer does: the set on the screen may not be the one the form was drawn for (a set's
/// answer leaves the forms' addresses as they were). Without, the screen again.
pub async fn clear(
    req: Req,
    State(db): State<Database>,
    Params(at): Params<url::ClearCounts>,
    Form(input): Form<ClearInput>,
) -> HtmlResult {
    pending::clear(&db, input.submit.as_str())
        .await
        .map_err(|message| corten::Error::new(message).with_status(StatusCode::CONFLICT))?;
    if req.mode != Mode::Action {
        return req.redirect(&url::InventoryManager {
            selection: at.selection,
        });
    }
    let left = pending::quantities(&db).await?;
    let totals = Totals::of(&left);
    req.patch(html! {
        <QueueTotals totals={totals} counted={&queue::fingerprint(&left)} />
        <ClearConfirm selection={&at.selection} totals={totals} />
        <UnqueuedCounts quantities={&left} />
        <IntakeError message={None} />
    })
}

/// The counts handed off as a pricing batch, with the cost and workflow chosen, once per submit
/// key. Refused when the counts moved since the screen showed them, checked here first and again
/// under the queue's lock, or when the seller moved.
pub async fn queue_batch(
    req: Req,
    State(db): State<Database>,
    Params(at): Params<url::QueueBatch>,
    Form(input): Form<QueueInput>,
) -> HtmlResult {
    let selection = at.selection;
    let input = input.filled();
    let handoff = match input.read(chrono::Utc::now().date_naive()) {
        Ok(handoff) => handoff,
        Err(errors) => {
            return refuse(&req, &db, &selection, &input, &errors, None).await;
        }
    };
    let quantities = pending::quantities(&db).await?;
    // The counts moving on is a conflict; a submit without a way to queue is invalid input.
    let problem = match (input.workflow, &input.request) {
        _ if quantities.is_empty() => Some((
            Refusal::Conflict,
            "No saved inventory is available to queue.",
        )),
        _ if queue::fingerprint(&quantities) != input.counted => Some((
            Refusal::Conflict,
            "The shared inventory queue changed. Review the refreshed quantities and queue again. No inventory was handed off.",
        )),
        (None, _) | (_, None) => Some((Refusal::Invalid, "Choose a way to queue the batch.")),
        _ => None,
    };
    let (Some(workflow), Some(key), None) = (input.workflow, &input.request, problem) else {
        let mut errors = Errors::new();
        if let Some((why, message)) = problem {
            errors.refuse(why, message);
        }
        return refuse(&req, &db, &selection, &input, &errors, Some(&quantities)).await;
    };
    let expected = queue::snapshot(&quantities);
    let request = Queue::entered(workflow, &handoff, &expected, &input.seller);
    let queued = match queue::queue(&db, key.as_str(), &request).await {
        Ok(queued) => queued,
        Err(NotQueued::Refused(why, message)) => {
            let mut errors = Errors::new();
            errors.refuse(why, message);
            let quantities = pending::quantities(&db).await?;
            return refuse(&req, &db, &selection, &input, &errors, Some(&quantities)).await;
        }
        Err(NotQueued::Failed(why) | NotQueued::Unrecorded(why)) => {
            return Err(corten::Error::new(why));
        }
    };
    let notice = format!(
        "Batch {} queued with {}. You can keep adding inventory.",
        queued.batch_number,
        handoff.described()
    );
    if req.mode != Mode::Action {
        return req.redirect_with_notice(&url::InventoryManager { selection }, notice);
    }
    // What is left to count after the hand-off; the script writes it into the rows on the page.
    let (left, batches) = tokio::join!(pending::quantities(&db), queue::batches(&db));
    let left = left?;
    let totals = Totals::of(&left);
    let next = input.after_queue();
    let none = Errors::new();
    let batches = batches.as_ref().map_err(String::as_str);
    let again = url::Batches {
        selection: selection.clone(),
    };
    req.patch(html! {
        <QueueNotice message={Some(&notice)} />
        <QueueTotals totals={totals} counted={&queue::fingerprint(&left)} />
        <ClearConfirm selection={&selection} totals={totals} />
        <QueueForm
            selection={&selection}
            input={&next}
            target={batches.ok().map(|b| &b.target)}
            errors={&none}
        />
        <BackgroundBatches selection={&selection} batches={batches} refused={None} />
        {ReadAgain { after: BATCHES_EVERY }.from(&again)}
        <UnqueuedCounts quantities={&left} />
    })
}

/// A queue refused, with the refusal's status: the form with why, and, when the counts are read
/// again, the totals they come to now. Without JavaScript, the whole screen. The form reads the
/// batches only for the patch; the whole screen reads them for itself.
async fn refuse(
    req: &Req,
    db: &Database,
    selection: &Selection,
    input: &QueueInput,
    errors: &Errors,
    quantities: Option<&HashMap<i32, i32>>,
) -> HtmlResult {
    req.invalid_with(
        errors,
        |patch| async move {
            let batches = queue::batches(db).await;
            let target = batches.as_ref().ok().map(|b| &b.target);
            let form = html! {
                <QueueForm selection={selection} input={input} target={target} errors={errors} />
            };
            match quantities {
                None => patch.draw(form),
                Some(quantities) => {
                    let totals = Totals::of(quantities);
                    patch.draw(html! {
                        {form}
                        <QueueTotals totals={totals} counted={&queue::fingerprint(quantities)} />
                        <ClearConfirm selection={selection} totals={totals} />
                    })
                }
            }
        },
        || async {
            let drawn = Drawn {
                input: Some(input),
                errors: Some(errors),
                ..Drawn::default()
            };
            page(req, db, selection, &drawn).await
        },
    )
    .await
}

/// The background batches as they are now, and the request to read them again.
pub async fn batches(
    req: Req,
    State(db): State<Database>,
    Params(at): Params<url::Batches>,
) -> HtmlResult {
    let batches = queue::batches(&db).await;
    let selection = &at.selection;
    let again = url::Batches {
        selection: selection.clone(),
    };
    req.patch_or(
        html! {
            <BackgroundBatches
                selection={selection}
                batches={batches.as_ref().map_err(String::as_str)}
                refused={None}
            />
            {ReadAgain { after: BATCHES_EVERY }.from(&again)}
        },
        || async {
            req.redirect(&url::InventoryManager {
                selection: selection.clone(),
            })
        },
    )
    .await
}

/// A queued batch's estimate rate as typed.
#[derive(Clone, Debug, Fields)]
pub struct RateInput {
    pub market_percent: String,
    pub per_card_deduction: String,
}

impl RateInput {
    fn read(&self) -> Result<CostRate, Errors> {
        let f = RateInput::FIELDS;
        let mut errors = Errors::new();
        let percent = queue::read_market_percent(&self.market_percent);
        let deduction = queue::read_per_card_deduction(&self.per_card_deduction);
        match (percent, deduction) {
            (Ok(market_rate), Ok(per_unit_deduction_cents)) => Ok(CostRate {
                market_rate,
                per_unit_deduction_cents,
            }),
            (percent, deduction) => {
                if let Err(message) = percent {
                    errors.add(f.market_percent, message);
                }
                if let Err(message) = deduction {
                    errors.add(f.per_card_deduction, message);
                }
                Err(errors)
            }
        }
    }
}

/// A queued batch estimated again at another rate; the earlier estimate stays in its history.
pub async fn change_rate(
    req: Req,
    State(db): State<Database>,
    Params(at): Params<url::ChangeRate>,
    Form(input): Form<RateInput>,
) -> HtmlResult {
    let changed = match input.read() {
        Ok(rate) => estimate::change_rate(&db, at.batch, rate)
            .await
            .map(drop)
            .map_err(|message| {
                let mut errors = Errors::new();
                errors.add_form(message);
                errors
            }),
        Err(errors) => Err(errors),
    };
    let selection = at.selection;
    let again = url::Batches {
        selection: selection.clone(),
    };
    if let Err(errors) = &changed {
        let (db, selection, again) = (&db, &selection, &again);
        return req
            .invalid_with(
                errors,
                |patch| async move {
                    let batches = queue::batches(db).await;
                    patch.draw(html! {
                        <BackgroundBatches
                            selection={selection}
                            batches={batches.as_ref().map_err(String::as_str)}
                            refused={Some((at.batch, errors))}
                        />
                        {ReadAgain { after: BATCHES_EVERY }.from(again)}
                    })
                },
                || async {
                    let message: Vec<&str> = errors
                        .form()
                        .into_iter()
                        .chain(errors.iter().map(|(_, m)| m))
                        .collect();
                    let message = format!(
                        "Batch {}'s rate was not changed: {}",
                        at.batch,
                        message.join(" ")
                    );
                    let drawn = Drawn {
                        error: Some(&message),
                        ..Drawn::default()
                    };
                    page(&req, db, selection, &drawn).await
                },
            )
            .await;
    }
    if req.mode != Mode::Action {
        return req.redirect(&url::InventoryManager { selection });
    }
    let batches = queue::batches(&db).await;
    req.patch(html! {
        <BackgroundBatches
            selection={&selection}
            batches={batches.as_ref().map_err(String::as_str)}
            refused={None}
        />
        {ReadAgain { after: BATCHES_EVERY }.from(&again)}
    })
}

#[cfg(test)]
mod tests {
    use super::typed_count;

    #[test]
    fn a_count_reads_as_the_script_reads_it() {
        for (typed, count) in [
            ("2", 2),
            (" 2", 2),
            ("1.0", 1),
            ("3 cards", 3),
            ("1e3", 1),
            ("-1", 0),
            ("", 0),
            ("abc", 0),
            ("2147483647", 2_147_483_647),
        ] {
            assert_eq!(typed_count(typed), Ok(count), "{typed:?}");
        }
        assert_eq!(
            typed_count("99999999999"),
            Err("A count of 99999999999 is too large.".to_owned())
        );
    }
}
