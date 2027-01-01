from __future__ import annotations

from typing import Any


def demo_documents() -> list[dict[str, Any]]:
    """Entirely synthetic demonstration corpus. Names/data are not verified real-world claims."""
    records = [
        ("demo-joes-bakery-expansion", "DEMO-BIZ-001", "Joe's Bakery — Expansion and equipment requirements", "synthetic_demo", "business_profile",
         "Joe's Bakery Ltd. is a fictional neighborhood bakery used only for this demonstration. Its planning note describes a proposed expansion of the production kitchen, additional ovens, proofing equipment, commercial refrigeration and improved ventilation. The renovation estimate in the sample permit is approximately 85,000 dollars. A supplier researching this lead should verify the permit, confirm the project schedule and ask whether the bakery has selected equipment vendors. The document describes a possible expansion opportunity, not a confirmed purchase order."),
        ("demo-bright-smile-facilities", "DEMO-BIZ-002", "Bright Smile Dental — HVAC and electrical upgrade", "synthetic_demo", "facility_announcement",
         "Bright Smile Dental Inc. is a fictional dental clinic in the demonstration corpus. A sample facilities brief describes an HVAC replacement, electrical capacity upgrade, treatment-room refurbishment and improved air circulation. Potential supplier categories include commercial HVAC contractors, electrical contractors, backup power providers and clinic fit-out specialists. The public-permit fixture mentions an HVAC and electrical upgrade. The project status, budget and procurement decision require direct confirmation."),
        ("demo-northstar-warehouse-operations", "DEMO-BIZ-003", "NorthStar Logistics — Warehouse and loading dock project", "synthetic_demo", "project_brief",
         "NorthStar Logistics LLC is a fictional logistics operator in the demonstration corpus. Its sample project brief describes warehouse mezzanine construction, loading-dock improvements, pallet racking, dock levellers, material handling equipment and yard traffic changes. Vendors may include warehouse automation integrators, structural contractors, forklift suppliers, dock equipment companies and safety-system providers. The sample permit indicates construction activity but does not prove that any vendor has been selected."),
        ("demo-maple-bistro-operations", "DEMO-BIZ-004", "Maple Leaf Bistro — Kitchen ventilation and patio", "synthetic_demo", "facility_announcement",
         "Maple Leaf Bistro is a fictional restaurant in this sample knowledge base. Its operations brief mentions a patio project, kitchen ventilation improvements, grease extraction, make-up air, fire suppression inspection and commercial cooking equipment. Relevant supplier opportunities may include kitchen exhaust contractors, HVAC firms, outdoor furniture suppliers and commercial kitchen installers. The fixture's permit text refers to a restaurant patio and kitchen ventilation. Verify scope and approval status before outreach."),
        ("demo-atlas-fabrication-capacity", "DEMO-BIZ-005", "Atlas Fabrication — Production capacity and plant upgrade", "synthetic_demo", "annual_report_extract",
         "Atlas Fabrication is a fictional industrial manufacturer created for this demonstration. Its synthetic annual-report extract describes plans to increase machining capacity, add a CNC work cell, improve compressed-air distribution, modernize electrical panels and introduce shop-floor production monitoring. Potential business needs include CNC machine tools, industrial automation, electrical engineering, compressed-air systems, predictive maintenance and manufacturing execution software. These statements are mock data for retrieval testing, not a real company disclosure."),
        ("demo-cedar-foods-cold-chain", "DEMO-BIZ-006", "Cedar Foods — Cold-chain distribution expansion", "synthetic_demo", "company_announcement",
         "Cedar Foods is a fictional packaged-food distributor. Its mock announcement describes a cold-chain expansion involving refrigerated storage, temperature monitoring, insulated loading areas, route optimization and backup power. Potential suppliers include refrigeration contractors, IoT temperature-monitoring providers, warehouse-management software vendors and logistics service providers. The opportunity is inferred from synthetic text and should not be represented as a verified procurement requirement."),
        ("demo-riverbend-hospital-procurement", "DEMO-BIZ-007", "Riverbend Medical Centre — Facility procurement overview", "synthetic_demo", "procurement_note",
         "Riverbend Medical Centre is a fictional healthcare facility. Its synthetic procurement overview lists generator maintenance, HVAC servicing, water-treatment equipment, medical-grade electrical works and facility-management services. Potential vendors should review applicable qualifications and tender conditions. This note is a test fixture only and does not represent an actual hospital tender."),
        ("demo-greenline-retail-digital", "DEMO-BIZ-008", "Greenline Retail — Storefront and digital operations", "synthetic_demo", "business_profile",
         "Greenline Retail is a fictional multi-location retailer. The mock profile describes storefront signage, point-of-sale upgrades, inventory visibility, energy-efficient lighting and branch-network connectivity. Relevant suppliers may include signage fabricators, POS vendors, retail analytics platforms, electrical contractors and managed network providers. The profile is synthetic and is intended to test multi-topic retrieval."),
        ("demo-northstar-safety", "DEMO-BIZ-003", "NorthStar Logistics — Warehouse safety requirements", "synthetic_demo", "technical_specification",
         "The fictional NorthStar Logistics warehouse safety note covers pedestrian segregation, dock barriers, reversing alerts, loading-bay lighting, fire detection, emergency exits and forklift-pedestrian proximity controls. It supports retrieval for warehouse safety and facility modernization queries. It is not an approved specification and should be validated against the actual site requirements."),
        ("demo-atlas-automation", "DEMO-BIZ-005", "Atlas Fabrication — Industrial automation roadmap", "synthetic_demo", "technical_specification",
         "The fictional Atlas Fabrication automation roadmap discusses programmable logic controllers, machine connectivity, OEE dashboards, condition monitoring, vibration sensors, energy metering and integration with production planning. Possible opportunities include industrial IoT, SCADA integration, edge gateways and factory analytics. No implementation vendor or budget is confirmed in this mock document."),
        ("demo-joes-bakery-supplier", "DEMO-BIZ-001", "Joe's Bakery — Supplier qualification checklist", "synthetic_demo", "procurement_note",
         "The fictional Joe's Bakery supplier checklist asks equipment vendors to provide installation references, electrical-load requirements, warranty terms, service coverage, food-contact compliance documents and operator training. It is a useful companion to the sample expansion brief for queries about bakery equipment sourcing and vendor qualification."),
        ("demo-bright-smile-energy", "DEMO-BIZ-002", "Bright Smile Dental — Energy and building services", "synthetic_demo", "technical_specification",
         "The fictional Bright Smile Dental building-services note discusses HVAC efficiency, electrical panel capacity, UPS provision for critical equipment, lighting upgrades and preventive maintenance. It can support queries about clinic facilities, electrical upgrades and energy management. The specification is illustrative, not a verified clinical engineering requirement."),
    ]
    return [
        {"document_id": r[0], "business_id": r[1], "title": r[2], "source": r[3], "document_type": r[4],
         "text": r[5], "source_url": None,
         "metadata": {"industry": _industry(r[1]), "country": "Demo only", "data_class": "synthetic", "owner": "Module 3 demo"}}
        for r in records
    ]


def _industry(business_id: str) -> str:
    return {
        "DEMO-BIZ-001": "food_service", "DEMO-BIZ-002": "healthcare", "DEMO-BIZ-003": "logistics",
        "DEMO-BIZ-004": "food_service", "DEMO-BIZ-005": "manufacturing", "DEMO-BIZ-006": "food_distribution",
        "DEMO-BIZ-007": "healthcare", "DEMO-BIZ-008": "retail",
    }.get(business_id, "general")


def benchmark_cases() -> list[dict[str, Any]]:
    cases = [
        ("bakery expansion commercial ovens kitchen renovation", "demo-joes-bakery-expansion"),
        ("bakery supplier qualification installation warranty", "demo-joes-bakery-supplier"),
        ("new oven proofing refrigeration production kitchen", "demo-joes-bakery-expansion"),
        ("bakery expansion permit estimated renovation project", "demo-joes-bakery-expansion"),
        ("food service equipment vendors bakery", "demo-joes-bakery-supplier"),
        ("dental clinic HVAC replacement and electrical capacity", "demo-bright-smile-facilities"),
        ("clinic air circulation treatment room refurbishment", "demo-bright-smile-facilities"),
        ("medical building services UPS electrical panel", "demo-bright-smile-energy"),
        ("dental facility energy efficiency HVAC maintenance", "demo-bright-smile-energy"),
        ("contractors for dental clinic electrical upgrade", "demo-bright-smile-facilities"),
        ("warehouse mezzanine loading dock construction", "demo-northstar-warehouse-operations"),
        ("logistics warehouse pallet racking dock levellers", "demo-northstar-warehouse-operations"),
        ("forklift pedestrian safety barriers warehouse", "demo-northstar-safety"),
        ("loading bay lighting fire detection and safety", "demo-northstar-safety"),
        ("warehouse automation and material handling suppliers", "demo-northstar-warehouse-operations"),
        ("restaurant kitchen exhaust grease extraction patio", "demo-maple-bistro-operations"),
        ("commercial kitchen ventilation make up air", "demo-maple-bistro-operations"),
        ("outdoor restaurant patio furniture suppliers", "demo-maple-bistro-operations"),
        ("food service kitchen fire suppression inspection", "demo-maple-bistro-operations"),
        ("restaurant HVAC and commercial cooking equipment", "demo-maple-bistro-operations"),
        ("manufacturer CNC machining capacity plant upgrade", "demo-atlas-fabrication-capacity"),
        ("PLC OEE dashboard industrial machine connectivity", "demo-atlas-automation"),
        ("factory predictive maintenance vibration sensor", "demo-atlas-automation"),
        ("compressed air electrical panel manufacturing plant", "demo-atlas-fabrication-capacity"),
        ("industrial IoT SCADA edge gateway production analytics", "demo-atlas-automation"),
    ]
    return [{"query": q, "relevant_document_ids": [doc]} for q, doc in cases]
